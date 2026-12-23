import { queryDb } from "@livestore/livestore";
import { useStore, useQuery, useClientDocument } from "@livestore/react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { motion, AnimatePresence } from "framer-motion";
import { events, tables } from "../livestore/schema";
import {
	commitmentTier,
	effectiveTx,
	fixedCategoriesFromForecasts,
	type CommitmentTier,
} from "../lib/derivations";
import { formatMoneyNumber, isNegative, sumAmounts } from "../lib/format";
import { useDebounce } from "../hooks/useDebounce";
import { boardForecasts, categoryYear } from "../lib/categoryYear";
import { CategoryTreemap } from "./categorias/CategoryTreemap";
import { CategoryYearTable } from "./categorias/CategoryYearTable";
import { TransactionModal } from "../components/TransactionModal";
import type { ChartMonthView, ForecastView } from "./types";
import { FilterBar, FilterSummary } from "./month/MonthFilters";

// ── LiveStore queries (module-level for stable refs) ──────────────────────
const txAll$ = queryDb(tables.transactions.orderBy("postedAt", "desc"));
const overlay$ = queryDb(tables.reviewOverlay);
const categories$ = queryDb(tables.categories.orderBy("id", "asc"));
const accounts$ = queryDb(tables.accounts.orderBy("label", "asc"));

// ── Types ──────────────────────────────────────────────────────────────────

interface TxView {
	id: string;
	accountId: string;
	postedAt: string;
	amount: string;
	rawDescription: string;
	description: string | null;
	merchantName: string | null;
	purpose: string | null;
	categoryId: string | null;
	month: string;
	paymentStatus: string;
	installmentMarker?: string | null;
	accountLabel?: string;
	reviewed: number;
	isInstallment: number;
	isSubscription: number;
}

interface ReviewPatch {
	description: string | null;
	merchantName: string | null;
	purpose: string | null;
	categoryId: string | null;
}

// ── Main component ─────────────────────────────────────────────────────────

export const MonthDetail = ({
	month,
	months,
	currentMonth,
	chart,
	forecasts,
	onSelectMonth,
}: {
	month: string;
	/** Months of the year table, oldest first. */
	months: ReadonlyArray<string>;
	currentMonth: string;
	chart: ChartMonthView | null;
	forecasts: ForecastView[];
	onSelectMonth: (month: string) => void;
}) => {
	const { store } = useStore();
	const [ui, setUi] = useClientDocument(tables.ui);
	const txRows = useQuery(txAll$) as ReadonlyArray<TxView>;
	const overlay = useQuery(overlay$);
	const categories = useQuery(categories$);
	const accounts = useQuery(accounts$);

	const overlayById = useMemo(
		() => new Map(overlay.map((o) => [o.transactionId, o])),
		[overlay],
	);
	const accountById = useMemo(
		() => new Map(accounts.map((a) => [a.id, a])),
		[accounts],
	);
	const categoryIds = useMemo(() => categories.map((c) => c.id), [categories]);
	const owners = useMemo(
		() => Array.from(new Set(accounts.map((a) => a.owner).filter(Boolean))),
		[accounts],
	);
	// Fixed-category set drives the commitment tier (ADR-0030).
	const fixedCategories = useMemo(
		() => fixedCategoriesFromForecasts(forecasts),
		[forecasts],
	);

	// Effective category (overlay first, then seed)
	const effectiveCat = useCallback(
		(tx: TxView) => overlayById.get(tx.id)?.categoryId ?? tx.categoryId,
		[overlayById],
	);

	// Transactions for this month, with the optimistic overlay baked in so edits
	// reflect in the treemap/sums immediately (not just the modal).
	const monthTxs = useMemo(
		() =>
			txRows
				.filter((t) => t.month === month)
				.map((t) => ({
					...effectiveTx(t, overlayById),
					accountLabel: accountById.get(t.accountId)?.label || t.accountId,
				})),
		[txRows, month, accountById, overlayById],
	);

	// ── The year by category, and the category it opens below ────────────
	const year = useMemo(
		() => categoryYear(txRows, overlayById, months, currentMonth),
		[txRows, overlayById, months, currentMonth],
	);
	const [focus, setFocus] = useState<{ category: string | null } | null>(null);
	const detailRef = useRef<HTMLDivElement>(null);
	const handlePick = useCallback(
		(pickedMonth: string, category: string | null) => {
			onSelectMonth(pickedMonth);
			setFocus({ category });
			if (category != null) {
				detailRef.current?.scrollIntoView({ behavior: "smooth", block: "start" });
			}
		},
		[onSelectMonth],
	);
	const isFuture = chart?.isFuture === 1;
	const monthForecasts = useMemo(
		() => boardForecasts(forecasts, isFuture),
		[forecasts, isFuture],
	);

	// ── Debounced text filter ───────────────────────────────────────────
	const [textInput, setTextInput] = useState(ui.textFilter ?? "");
	const debouncedText = useDebounce(textInput, 200);

	// Sync debounced text back to LiveStore UI
	useEffect(() => {
		setUi({ textFilter: debouncedText || null });
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [debouncedText]);

	// Apply filters
	const filtered = useMemo(() => {
		const cat = ui.categoryFilter?.trim().toLowerCase() ?? null;
		const text = debouncedText.trim().toLowerCase() || null;
		return monthTxs.filter((tx) => {
			if (ui.installmentsOnly && !tx.isInstallment) return false;
			if (ui.subscriptionsOnly && !tx.isSubscription) return false;
			if (
				ui.tierFilter &&
				commitmentTier(tx, fixedCategories) !==
					(ui.tierFilter as CommitmentTier)
			)
				return false;
			if (ui.unreviewedOnly && tx.reviewed) return false;
			if (ui.uncategorizedOnly && (effectiveCat(tx) ?? "") !== "") return false;
			if (ui.accountFilter && tx.accountId !== ui.accountFilter) return false;
			if (ui.ownerFilter) {
				if ((accountById.get(tx.accountId)?.owner ?? "") !== ui.ownerFilter)
					return false;
			}
			if (cat) {
				if (!(effectiveCat(tx) ?? "").toLowerCase().includes(cat)) return false;
			}
			if (text) {
				const haystack = [
					tx.description,
					tx.merchantName,
					tx.rawDescription,
					effectiveCat(tx),
				]
					.filter(Boolean)
					.join(" ")
					.toLowerCase();
				if (!haystack.includes(text)) return false;
			}
			return true;
		});
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [
		monthTxs,
		overlayById,
		accountById,
		ui,
		debouncedText,
		effectiveCat,
		fixedCategories,
	]);

	// Filter sums
	const sums = useMemo(() => {
		const out = filtered
			.filter((t) => isNegative(t.amount))
			.map((t) => t.amount);
		const inc = filtered
			.filter((t) => !isNegative(t.amount))
			.map((t) => t.amount);
		return { saidas: Math.abs(sumAmounts(out)), entradas: sumAmounts(inc) };
	}, [filtered]);

	// Modal state — stable setter
	const [modalTx, setModalTx] = useState<TxView | null>(null);

	const onEdit = useCallback((tx: TxView) => setModalTx(tx), []);

	const handleCloseModal = useCallback(() => setModalTx(null), []);

	const submit = useCallback(
		(transactionId: string, patch: ReviewPatch) => {
			store.commit(
				events.reviewSubmitted({
					writeId: crypto.randomUUID(),
					transactionId,
					patch,
					submittedAt: Date.now(),
				}),
			);
		},
		[store],
	);

	const handleModalSubmit = useCallback(
		(txId: string, patch: ReviewPatch) => {
			submit(txId, patch);
			setModalTx(null);
		},
		[submit],
	);

	const hasFilters =
		ui.installmentsOnly ||
		ui.subscriptionsOnly ||
		!!ui.tierFilter ||
		ui.unreviewedOnly ||
		ui.uncategorizedOnly ||
		!!ui.accountFilter ||
		!!ui.ownerFilter ||
		!!ui.categoryFilter ||
		!!ui.textFilter;

	// Installment stats for the month
	const installments = useMemo(
		() => monthTxs.filter((t) => t.isInstallment === 1),
		[monthTxs],
	);
	const installmentSum = Math.abs(
		sumAmounts(installments.map((t) => t.amount)),
	);

	return (
		<div style={{ paddingBottom: 80 }}>
			<CategoryYearTable
				year={year}
				currentMonth={currentMonth}
				selectedMonth={month}
				selectedCategory={focus?.category ?? null}
				onPick={handlePick}
			/>

			<div ref={detailRef} style={{ scrollMarginTop: 64 }}>
				<MonthSummary
					month={month}
					isFuture={isFuture}
					installmentCount={installments.length}
					installmentSum={installmentSum}
				/>
			</div>

			{/* ── Filter bar ── */}
			<FilterBar
				ui={ui}
				textInput={textInput}
				setUi={setUi}
				onTextInput={setTextInput}
				owners={owners}
				accounts={accounts}
				hasFilters={hasFilters}
			/>

			{/* ── Filter summary strip ── */}
			<AnimatePresence>
				{hasFilters && (
					<motion.div
						initial={{ opacity: 0, height: 0 }}
						animate={{ opacity: 1, height: "auto" }}
						exit={{ opacity: 0, height: 0 }}
						style={{ overflow: "hidden" }}
					>
						<FilterSummary
							count={filtered.length}
							saidas={sums.saidas}
							entradas={sums.entradas}
							selectedCount={0}
						/>
					</motion.div>
				)}
			</AnimatePresence>

			{/* ── Categories as a drillable treemap (parent → sub → txs) ── */}
			<div style={{ marginTop: 12 }}>
				<CategoryTreemap
					txs={filtered}
					overlayMap={overlayById}
					onEditTx={onEdit}
					fixedCategories={fixedCategories}
					forecasts={monthForecasts}
					focus={focus}
				/>
			</div>

			{/* ── Edit modal ── */}
			<AnimatePresence>
				{modalTx && (
					<TransactionModal
						tx={modalTx}
						overlay={overlayById.get(modalTx.id)}
						similarTxs={txRows.filter(
							(t) =>
								t.id !== modalTx.id &&
								(effectiveCat(t) === effectiveCat(modalTx) ||
									(t.merchantName && t.merchantName === modalTx.merchantName)),
						)}
						overlayById={overlayById}
						categories={categoryIds}
						onSubmit={(patch) => handleModalSubmit(modalTx.id, patch)}
						onClose={handleCloseModal}
					/>
				)}
			</AnimatePresence>

			{/* Category datalist */}
			<datalist id="phai-cats">
				{categoryIds.map((c) => (
					<option key={c} value={c} />
				))}
			</datalist>
		</div>
	);
};

// ── Month heading ──────────────────────────────────────────────────────────

const MONTH_LABEL = new Intl.DateTimeFormat("pt-BR", {
	month: "long",
	year: "numeric",
});

const MonthSummary = ({
	month,
	isFuture,
	installmentCount,
	installmentSum,
}: {
	month: string;
	isFuture: boolean;
	installmentCount: number;
	installmentSum: number;
}) => {
	const [y, m] = month.split("-").map(Number);
	const label = MONTH_LABEL.format(new Date(y, m - 1, 1));
	return (
		<div style={{ padding: "28px 0 10px" }}>
			<h2
				style={{
					fontFamily: "var(--font-display)",
					fontSize: "1.3rem",
					lineHeight: 1.25,
					margin: "0 0 2px",
				}}
			>
				{label.charAt(0).toUpperCase() + label.slice(1)} por dentro
			</h2>
			<p style={{ margin: 0, fontSize: 15, color: "var(--muted)" }}>
				{isFuture ? "O que está previsto para o mês. " : "O que já saiu no mês. "}
				{installmentCount > 0 &&
					`${installmentCount} ${installmentCount === 1 ? "parcela soma" : "parcelas somam"} ${formatMoneyNumber(installmentSum)}.`}
			</p>
		</div>
	);
};
