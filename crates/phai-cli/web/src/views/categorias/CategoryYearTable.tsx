import {
	useEffect,
	useMemo,
	useRef,
	useState,
	type CSSProperties,
	type ReactNode,
} from "react";
import { categoryEmoji } from "../../lib/categoryEmoji";
import { NO_CATEGORY, categoryName } from "../../lib/categoryName";
import type { CategoryYear, CategoryYearRow } from "../../lib/categoryYear";

const WHOLE = new Intl.NumberFormat("pt-BR", { maximumFractionDigits: 0 });
const PERCENT = new Intl.NumberFormat("pt-BR", {
	style: "percent",
	maximumFractionDigits: 1,
});
const LIST = new Intl.ListFormat("pt-BR", { type: "conjunction" });
const MONTH = new Intl.DateTimeFormat("pt-BR", { month: "short" });

const monthShort = (month: string): string => {
	const [y, m] = month.split("-").map(Number);
	return MONTH.format(new Date(y, m - 1, 1)).replace(".", "");
};

/** Whole reais; a dot for nothing, so the amounts stand out. */
const amount = (value: number): string =>
	Math.round(value) === 0 ? "·" : WHOLE.format(value);

/** The table's conclusion: which categories take most of the money. */
export const biggestCategories = (year: CategoryYear): string | null => {
	const top = year.rows.slice(0, 3);
	if (top.length < 3) return null;
	const share = top.reduce((sum, r) => sum + r.share, 0);
	const names = LIST.format(
		top.map((r, i) => (i === 0 ? categoryName(r.slug) : categoryName(r.slug).toLowerCase())),
	);
	return `${names} levaram ${PERCENT.format(Math.round(share * 100) / 100)} do que saiu no ano.`;
};

/**
 * "Para onde foi o dinheiro": every category across the year. Picking an amount
 * opens that category in that month, in the detail below the table.
 */
export const CategoryYearTable = ({
	year,
	currentMonth,
	selectedMonth,
	selectedCategory,
	onPick,
}: {
	year: CategoryYear;
	currentMonth: string;
	selectedMonth: string;
	selectedCategory: string | null;
	/** `category` is null when only the month was picked. */
	onPick: (month: string, category: string | null) => void;
}) => {
	const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
	const splittable = useMemo(
		() => year.rows.filter((r) => r.subs.length > 0).map((r) => r.id),
		[year],
	);

	// On a narrow screen the months scroll sideways: keep the chosen one in view.
	const scrollRef = useRef<HTMLDivElement>(null);
	const selectedRef = useRef<HTMLTableCellElement>(null);
	const hasRows = year.rows.length > 0;
	useEffect(() => {
		const box = scrollRef.current;
		const cell = selectedRef.current;
		if (!box || !cell || box.scrollWidth <= box.clientWidth) return;
		box.scrollLeft = cell.offsetLeft + cell.offsetWidth - box.clientWidth;
	}, [selectedMonth, hasRows]);
	if (!hasRows) return null;

	const allOpen = splittable.length > 0 && splittable.every((id) => open.has(id));
	const toggle = (id: string) =>
		setOpen((prev) => {
			const next = new Set(prev);
			if (!next.delete(id)) next.add(id);
			return next;
		});
	const conclusion = biggestCategories(year);
	const cells = { months: year.months, selectedMonth, selectedCategory, onPick };

	return (
		<section aria-label="gastos por categoria, mês a mês" style={{ marginTop: 20 }}>
			<div
				style={{
					display: "flex",
					alignItems: "flex-end",
					justifyContent: "space-between",
					gap: "4px 24px",
					flexWrap: "wrap",
					marginBottom: 10,
				}}
			>
				<div>
					<h2 style={titleStyle}>Para onde foi o dinheiro</h2>
					{conclusion && (
						<p style={{ margin: 0, fontSize: 15, color: "var(--muted)" }}>
							{conclusion}
						</p>
					)}
				</div>
				<button
					type="button"
					className="pressable"
					onClick={() => setOpen(new Set(allOpen ? [] : splittable))}
					style={toggleAllStyle}
				>
					{allOpen ? "fechar subcategorias" : "abrir subcategorias"}
				</button>
			</div>

			<div ref={scrollRef} style={{ overflowX: "auto", position: "relative" }}>
				<table style={tableStyle}>
					<thead>
						<tr>
							<th scope="col" style={{ ...headStyle, ...nameCell }}>
								Categoria
							</th>
							{year.months.map((m) => (
								<th
									key={m}
									ref={m === selectedMonth ? selectedRef : undefined}
									scope="col"
									style={{ ...headStyle, ...monthTint(m === selectedMonth) }}
								>
									<button
										type="button"
										onClick={() => onPick(m, null)}
										style={cellButton(true)}
										aria-pressed={m === selectedMonth}
									>
										{monthShort(m)}
										{m === currentMonth ? "*" : ""}
									</button>
								</th>
							))}
							<th scope="col" style={headStyle}>
								Total
							</th>
							<th scope="col" style={headStyle}>
								Média
							</th>
							<th scope="col" style={headStyle}>
								%
							</th>
							<th scope="col" style={headStyle}>
								no ano
							</th>
						</tr>
					</thead>
					<tbody>
						{year.rows.flatMap((row) => [
							<Row
								key={row.id}
								row={row}
								{...cells}
								name={
									<ParentName
										row={row}
										open={open.has(row.id)}
										onToggle={() => toggle(row.id)}
									/>
								}
							/>,
							...(open.has(row.id)
								? row.subs.map((sub) => (
										<Row
											key={`${row.id}/${sub.slug}`}
											row={sub}
											{...cells}
											sub
											name={categoryName(sub.slug)}
										/>
									))
								: []),
						])}
						<Row row={year.total} {...cells} name="Total de saídas" footer />
					</tbody>
				</table>
			</div>
			<p style={{ margin: "8px 0 0", fontSize: 13, color: "var(--muted)" }}>
				<strong>Como ler:</strong> valores em reais, sem centavos. Compra no
				cartão conta no mês em que a fatura é paga. * mês em andamento, fora da
				média. Clique em um valor para ver o que há nele.
			</p>
		</section>
	);
};

const ParentName = ({
	row,
	open,
	onToggle,
}: {
	row: CategoryYearRow;
	open: boolean;
	onToggle: () => void;
}) => {
	const label = (
		<>
			<span aria-hidden style={{ marginRight: 7 }}>
				{categoryEmoji(row.id === NO_CATEGORY ? null : row.id)}
			</span>
			{categoryName(row.slug)}
		</>
	);
	if (row.subs.length === 0) return <span style={{ paddingLeft: 16 }}>{label}</span>;
	return (
		<button
			type="button"
			onClick={onToggle}
			aria-expanded={open}
			style={{ ...cellButton(true), textAlign: "left" }}
		>
			<span
				aria-hidden
				style={{ display: "inline-block", width: 16, color: "var(--muted)" }}
			>
				{open ? "▾" : "▸"}
			</span>
			{label}
		</button>
	);
};

const Row = ({
	row,
	name,
	months,
	selectedMonth,
	selectedCategory,
	onPick,
	sub = false,
	footer = false,
}: {
	row: CategoryYearRow;
	name: ReactNode;
	months: ReadonlyArray<string>;
	selectedMonth: string;
	selectedCategory: string | null;
	onPick: (month: string, category: string | null) => void;
	sub?: boolean;
	footer?: boolean;
}) => {
	const strong = !sub;
	const cell: CSSProperties = {
		...bodyStyle,
		fontWeight: strong ? 600 : 400,
		color: sub ? "var(--muted)" : "var(--text)",
		borderTop: footer ? "2px solid var(--border)" : undefined,
	};
	return (
		<tr>
			<th
				scope="row"
				style={{ ...cell, ...nameCell, paddingLeft: sub ? 46 : 6 }}
			>
				{name}
			</th>
			{row.byMonth.map((value, i) => {
				const month = months[i];
				const picked =
					!footer && month === selectedMonth && row.id === selectedCategory;
				const empty = Math.round(value) === 0;
				return (
					<td key={month} style={{ ...cell, ...monthTint(month === selectedMonth) }}>
						{empty ? (
							<span style={{ color: "var(--muted2)" }}>·</span>
						) : (
							<button
								type="button"
								onClick={() => onPick(month, footer ? null : row.id)}
								aria-pressed={picked}
								style={{
									...cellButton(strong),
									textDecoration: picked ? "underline 2px var(--purple)" : "none",
									textUnderlineOffset: 3,
								}}
							>
								{amount(value)}
							</button>
						)}
					</td>
				);
			})}
			<td style={cell}>{amount(row.total)}</td>
			<td style={cell}>{row.average == null ? "·" : amount(row.average)}</td>
			<td style={cell}>{PERCENT.format(row.share)}</td>
			<td style={cell}>
				<Sparkbars values={row.byMonth} faded={sub} />
			</td>
		</tr>
	);
};

/** The shape of the year for one row, on the row's own scale. */
const Sparkbars = ({
	values,
	faded,
}: {
	values: ReadonlyArray<number>;
	faded: boolean;
}) => {
	const max = Math.max(...values, 1);
	const step = 6;
	return (
		<svg
			width={values.length * step}
			height={16}
			aria-hidden
			style={{ display: "inline-block", verticalAlign: "middle" }}
		>
			{values.map((v, i) => {
				const h = (v / max) * 16;
				return (
					<rect
						key={i}
						x={i * step}
						y={16 - h}
						width={step - 1.5}
						height={h}
						fill="var(--outflow)"
						opacity={faded ? 0.5 : 1}
					/>
				);
			})}
		</svg>
	);
};

const titleStyle: CSSProperties = {
	fontFamily: "var(--font-display)",
	fontSize: "1.3rem",
	lineHeight: 1.25,
	margin: "0 0 2px",
};

const toggleAllStyle: CSSProperties = {
	background: "transparent",
	color: "var(--purple)",
	border: "1px solid var(--border)",
	borderRadius: "var(--radius-full)",
	padding: "4px 14px",
	fontSize: 13,
	fontFamily: "var(--font-body)",
	cursor: "pointer",
};

const tableStyle: CSSProperties = {
	width: "100%",
	minWidth: 1080,
	borderCollapse: "separate",
	borderSpacing: 0,
	fontSize: 13,
	fontVariantNumeric: "tabular-nums",
};

const bodyStyle: CSSProperties = {
	padding: "4px 6px",
	textAlign: "right",
	whiteSpace: "nowrap",
	borderBottom: "1px solid var(--border)",
	background: "var(--bg)",
};

const headStyle: CSSProperties = {
	...bodyStyle,
	background: "var(--surface)",
	fontWeight: 600,
	color: "var(--muted)",
};

/** The first column stays put while the months scroll on a narrow screen. */
const nameCell: CSSProperties = {
	position: "sticky",
	left: 0,
	zIndex: 1,
	textAlign: "left",
};

const monthTint = (selected: boolean): CSSProperties =>
	selected
		? { background: "color-mix(in srgb, var(--purple) 8%, var(--bg))" }
		: {};

const cellButton = (strong: boolean): CSSProperties => ({
	background: "transparent",
	border: "none",
	padding: 0,
	font: "inherit",
	fontWeight: strong ? 600 : 400,
	color: "inherit",
	cursor: "pointer",
	whiteSpace: "nowrap",
});
