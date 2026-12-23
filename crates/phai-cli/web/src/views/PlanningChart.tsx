import React, { useMemo, useRef, useState, useEffect } from "react";
import { formatMoneyNumber, formatMoneyRounded } from "../lib/format";
import { CountMoney } from "../components/ui";
import { useDnd } from "../lib/dnd";
import type { ChartMonthView, ChartMode } from "./types";
import {
	BASELINE,
	H,
	PAD,
	W,
	bh,
	buildModel,
	cashY,
	currentMonthKey,
	extendScale,
	firstShortfallMonth,
	innerH,
	innerW,
	scenarioBarDeltas,
	scenarioSliceExtents,
	solveRequiredSaving,
	type ChartModel,
	type ScenarioBarDelta,
} from "./chart/model";
import {
	CashGrid,
	CashLegend,
	FlowHatches,
	MonthAxisLabel,
	MonthBars,
} from "./chart/CashBars";
import {
	CashHoverCard,
	ExpensesHoverCard,
	HoverCardShell,
	SegmentHoverCard,
	type ChartHoverDatum,
} from "./chart/ChartHoverCard";

export { buildModel } from "./chart/model";
import type {
	CategoryMonthSeries,
	ScenarioMonthItem,
	SubSlice,
} from "../lib/derivations";

// Qualitative palette for the per-category "Despesas" stacked bars. Kept
// distinct from the semantic income (cyan/green) and expense (rose) hues so a
// category colour never reads as "income" or "balance". Last entry stays a
// neutral grey for the rolled-up "outros" bucket.
const CAT_COLORS = [
	"#6d4aff", // purple
	"#2563eb", // blue
	"#d97706", // amber
	"#0891b2", // teal
	"#db2777", // pink
	"#7c3aed", // violet
	"#9a9aae", // neutral grey ("outros")
];
const catColor = (index: number, total: number): string =>
	index === total - 1 && total > CAT_COLORS.length
		? "#9a9aae"
		: CAT_COLORS[index % CAT_COLORS.length];

/** Overlay box matching the SVG plot, so columns line up with the bars. */
const PLOT_INSET = {
	position: "absolute",
	top: 0,
	bottom: 0,
	left: `${(PAD.left / W) * 100}%`,
	right: `${(PAD.right / W) * 100}%`,
} as const;

// ── Public component ───────────────────────────────────────────────────────

export const PlanningChart = ({
	months,
	categorySeries,
	subSeries,
	selectedMonth,
	onSelectMonth,
	onDropForecast,
	scenarioBalances = null,
	scenarioMonths = null,
	scenarioItemsByMonth = null,
}: {
	months: ReadonlyArray<ChartMonthView>;
	categorySeries: CategoryMonthSeries;
	/** month → parent → subcategory slices, for the per-segment hover. */
	subSeries: Map<string, Map<string, SubSlice[]>>;
	selectedMonth: string | null;
	onSelectMonth: (month: string) => void;
	onDropForecast: (forecastId: string, targetMonth: string) => void;
	/**
	 * Active planning scenario's projected saldo per month (aligned with
	 * `months`; null = no data for that month). Renders as a second dashed
	 * line with a shaded wedge vs the baseline (ADR-0037).
	 */
	scenarioBalances?: ReadonlyArray<number | null> | null;
	/** The active scenario's full chart projection, for the bar slices. */
	scenarioMonths?: ReadonlyArray<ChartMonthView> | null;
	/** month → the scenario's changes hitting it, for the hover card. */
	scenarioItemsByMonth?: ReadonlyMap<string, ScenarioMonthItem[]> | null;
}) => {
	// Extra bar flow the active scenario adds per future month (teal slices).
	const scenarioDeltas = useMemo(
		() =>
			scenarioMonths && scenarioMonths.length > 0
				? scenarioBarDeltas(months, scenarioMonths)
				: null,
		[months, scenarioMonths],
	);
	const model = useMemo(() => {
		const base = buildModel(months);
		const extras = [
			...(scenarioBalances ?? []),
			...(scenarioDeltas ? scenarioSliceExtents(months, scenarioDeltas) : []),
		];
		return extras.length > 0 ? extendScale(base, extras) : base;
	}, [months, scenarioBalances, scenarioDeltas]);
	// The chart is a single year-overview (cash) view — the old Cash/Expenses
	// toggle was removed; the per-category breakdown lives in the "categorias" tab.
	const mode: ChartMode = "caixa";

	const handleKeyDown = (e: React.KeyboardEvent) => {
		const n = months.length;
		if (!n) return;
		const cur = selectedMonth
			? months.findIndex((m) => m.month === selectedMonth)
			: -1;
		let next = cur;
		switch (e.key) {
			case "ArrowLeft":
				next = cur > 0 ? cur - 1 : 0;
				break;
			case "ArrowRight":
				next = cur < n - 1 ? cur + 1 : n - 1;
				break;
			case "Home":
				next = 0;
				break;
			case "End":
				next = n - 1;
				break;
			default:
				return;
		}
		e.preventDefault();
		if (next !== cur && next >= 0) onSelectMonth(months[next].month);
	};

	if (months.length === 0) return null;

	return (
		<div
			tabIndex={0}
			role="application"
			aria-label="gráfico de caixa — use ←→ para mudar de mês"
			onKeyDown={handleKeyDown}
			style={{ outline: "none" }}
		>
			<FullChart
				months={months}
				model={model}
				mode={mode}
				categorySeries={categorySeries}
				subSeries={subSeries}
				selectedMonth={selectedMonth}
				onSelectMonth={onSelectMonth}
				onDropForecast={onDropForecast}
				scenarioBalances={scenarioBalances}
				scenarioDeltas={scenarioDeltas}
				scenarioItemsByMonth={scenarioItemsByMonth}
			/>
		</div>
	);
};

// ── Full chart ─────────────────────────────────────────────────────────────

const FullChart = ({
	months,
	model,
	mode,
	categorySeries,
	subSeries,
	selectedMonth,
	onSelectMonth,
	onDropForecast,
	scenarioBalances,
	scenarioDeltas,
	scenarioItemsByMonth,
}: {
	months: ReadonlyArray<ChartMonthView>;
	model: ChartModel;
	mode: ChartMode;
	categorySeries: CategoryMonthSeries;
	subSeries: Map<string, Map<string, SubSlice[]>>;
	selectedMonth: string | null;
	onSelectMonth: (month: string) => void;
	onDropForecast: (forecastId: string, targetMonth: string) => void;
	scenarioBalances?: ReadonlyArray<number | null> | null;
	scenarioDeltas: ReadonlyMap<string, ScenarioBarDelta> | null;
	scenarioItemsByMonth?: ReadonlyMap<string, ScenarioMonthItem[]> | null;
}) => {
	const [hover, setHover] = useState<number | null>(null);
	// Per-segment hover in the expenses-bars mode: which (month, category) slice.
	const [hoverSeg, setHoverSeg] = useState<{ i: number; cat: string } | null>(
		null,
	);
	const n = months.length;
	const slot = innerW / n;
	const scrollRef = useRef<HTMLDivElement>(null);
	const selectedIndex = months.findIndex((m) => m.month === selectedMonth);
	// On a narrow screen the chart scrolls sideways: keep the month in view.
	useEffect(() => {
		const el = scrollRef.current;
		if (!el || selectedIndex < 0) return;
		const center = (PAD.left + slot * (selectedIndex + 0.5)) / W;
		el.scrollLeft = center * el.scrollWidth - el.clientWidth / 2;
	}, [selectedIndex, slot]);
	// Wide bar for expenses-only mode
	const expBarW = Math.min(24, slot * 0.55);

	const midX = (i: number) => PAD.left + slot * i + slot * 0.5;

	const firstFuture = months.findIndex((m) => m.isFuture === 1);
	const realLine =
		firstFuture === -1
			? model.balances
			: model.balances.slice(0, firstFuture + 1);
	const fcLine = firstFuture === -1 ? [] : model.balances.slice(firstFuture);
	const zeroY = cashY(0, model.cashMin, model.cashSpan);

	const linePath = (vals: number[], offset = 0) =>
		vals
			.map(
				(b, k) =>
					`${k === 0 ? "M" : "L"} ${midX(offset + k)} ${cashY(b, model.cashMin, model.cashSpan)}`,
			)
			.join(" ");

	const isExpensesMode = mode.startsWith("despesas");

	// Structured per-month detail for the floating hover card: flows split into
	// realized + forecast, the baseline saldo, the category breakdown, and the
	// active scenario's saldo + changes for that month (ADR-0037).
	const hoverData = useMemo<ChartHoverDatum[]>(
		() =>
			months.map((m, i) => {
				const catMap = categorySeries.byMonth.get(m.month);
				const cats = catMap
					? Array.from(catMap.entries())
							.map(([name, mag]) => ({
								name,
								mag,
								color: catColor(
									categorySeries.categories.indexOf(name),
									categorySeries.categories.length,
								),
							}))
							.sort((a, b) => b.mag - a.mag)
					: [];
				return {
					label: m.label,
					isFuture: m.isFuture === 1,
					realIn: model.realIns[i],
					fcIn: model.fcIns[i],
					realOut: model.realOuts[i],
					fcOut: model.fcOuts[i],
					balance: model.balances[i],
					scenarioBalance: scenarioBalances?.[i] ?? null,
					scenarioItems: scenarioItemsByMonth?.get(m.month) ?? [],
					cats,
				};
			}),
		[months, model, categorySeries, scenarioBalances, scenarioItemsByMonth],
	);

	// Year totals
	const yearIn = model.realIns.reduce((s, v, i) => s + v + model.fcIns[i], 0);
	const yearOut = model.realOuts.reduce(
		(s, v, i) => s + v + model.fcOuts[i],
		0,
	);

	// Goal readout (ADR-0031): does the projected year stay solvent, and if not
	// what monthly cut would fix it?
	const goal = useMemo(() => {
		const shortfall = firstShortfallMonth(model, months);
		return {
			shortfall,
			label: shortfall
				? (months.find((m) => m.month === shortfall)?.label ?? shortfall)
				: null,
			solution: solveRequiredSaving(model, months),
		};
	}, [model, months]);

	return (
		<div>
			{/* Year totals and legend in one row, with the solvency warning as its
			    own amber pill (it's an alert, not another total). */}
			<div
				style={{
					display: "flex",
					alignItems: "center",
					gap: "6px 18px",
					fontSize: 13,
					paddingBottom: 10,
					flexWrap: "wrap",
					color: "var(--muted)",
				}}
			>
				<CashLegend
					year={new Date().getFullYear()}
					inflow={yearIn}
					outflow={yearOut}
					money={formatMoneyRounded}
				/>
				{!isExpensesMode && goal.shortfall && (
					<span
						style={{
							color: "var(--amber)",
							background: "rgba(180,83,9,0.08)",
							borderRadius: "var(--radius-full)",
							padding: "2px 10px",
						}}
					>
						⚠ fica no vermelho em {goal.label} ·{" "}
						{goal.solution.achievable ? (
							<>
								corte <CountMoney value={goal.solution.monthlySaving} />
								/mês para não ficar no vermelho
							</>
						) : (
							"inalcançável só cortando"
						)}
					</span>
				)}
			</div>

			{/* Category legend for the Despesas modes (D3) */}
			{isExpensesMode && categorySeries.categories.length > 0 && (
				<div
					className="mono"
					style={{
						display: "flex",
						gap: 12,
						flexWrap: "wrap",
						fontSize: 10,
						color: "var(--muted)",
						paddingBottom: 8,
					}}
				>
					{categorySeries.categories.map((cat, ci) => (
						<span
							key={cat}
							style={{ display: "flex", alignItems: "center", gap: 4 }}
						>
							<span
								style={{
									width: 8,
									height: 8,
									borderRadius: 2,
									background: catColor(ci, categorySeries.categories.length),
								}}
							/>
							{cat}
						</span>
					))}
				</div>
			)}

			<div ref={scrollRef} className="chart-scroll">
			<div className="contain-chart" style={{ position: "relative" }}>
				<svg
					viewBox={`0 0 ${W} ${H}`}
					width="100%"
					role="img"
					aria-label={
						mode === "caixa"
							? "gráfico mensal de caixa — barras de entradas e saídas, linha de saldo"
							: "gráfico mensal de despesas"
					}
					style={{ display: "block" }}
				>
					<defs>
						<FlowHatches />
						{/* Forecast expense — lighter solid (no hatch) */}
						<linearGradient id="fc-exp-bar" x1="0" x2="0" y1="0" y2="1">
							<stop offset="0%" stopColor="#fda4af" />
							<stop offset="100%" stopColor="#fecdd3" />
						</linearGradient>
						{/* Forecast expense area fill for line mode */}
						<linearGradient id="fc-exp-area" x1="0" x2="0" y1="0" y2="1">
							<stop offset="0%" stopColor="#e11d48" stopOpacity={0.08} />
							<stop offset="100%" stopColor="#e11d48" stopOpacity={0.02} />
						</linearGradient>
					</defs>

					{mode === "caixa" ? (
						<CashGrid model={model} />
					) : (
						<line
							x1={PAD.left}
							x2={W - PAD.right}
							y1={BASELINE}
							y2={BASELINE}
							stroke="var(--border)"
							strokeWidth={0.5}
						/>
					)}

					{/* ── Caixa mode: income + expense bars + balance line ── */}
					{mode === "caixa" &&
						months.map((m, i) => {
							const isSel = m.month === selectedMonth;
							const isHov = hover === i && !isSel;
							return (
								<g key={m.month}>
									{(isSel || isHov) && (
										<rect
											x={PAD.left + slot * i}
											y={PAD.top}
											width={slot}
											height={H - PAD.top - 4}
											rx={4}
											fill={
												isSel ? "rgba(109,74,255,0.08)" : "rgba(0,0,0,0.025)"
											}
										/>
									)}
									<MonthBars
										model={model}
										i={i}
										center={midX(i)}
										slot={slot}
										scenarioDelta={scenarioDeltas?.get(m.month) ?? null}
									/>
									<MonthAxisLabel
										x={midX(i)}
										label={m.label}
										net={
											model.realIns[i] +
											model.fcIns[i] -
											model.realOuts[i] -
											model.fcOuts[i]
										}
										selected={isSel}
									/>
								</g>
							);
						})}

					{/* ── Despesas-barras mode: expense bars only, wider ── */}
					{mode === "despesas-barras" &&
						months.map((m, i) => {
							const rOut = bh(model.realOuts[i], model.expMaxBar);
							const fOut = bh(model.fcOuts[i], model.expMaxBar);
							const isSel = m.month === selectedMonth;
							const isHov = hover === i && !isSel;
							const bx = midX(i) - expBarW / 2;

							return (
								<g key={m.label}>
									{(isSel || isHov) && (
										<rect
											x={PAD.left + slot * i}
											y={PAD.top}
											width={slot}
											height={innerH + 2}
											fill={
												isSel ? "rgba(225,29,72,0.06)" : "rgba(0,0,0,0.025)"
											}
										/>
									)}

									{/* Stacked expense segments by parent category (D3). Realized
									    distribution per month; future months (no realized txs)
									    fall back to the plain total bar. */}
									{(() => {
										const catMags = categorySeries.byMonth.get(m.month);
										if (!catMags || catMags.size === 0) {
											// No category data → plain total bar (e.g. future).
											const tot = rOut + fOut;
											return tot > 0.5 ? (
												<rect
													x={bx}
													y={BASELINE - tot}
													width={expBarW}
													height={tot}
													rx={3}
													fill="url(#fc-exp-bar)"
												/>
											) : null;
										}
										let yCursor = BASELINE;
										const nCats = categorySeries.categories.length;
										const catTotal = Array.from(
											catMags.values(),
										).reduce((a, b) => a + b, 0);
										return categorySeries.categories.map((cat, ci) => {
											const mag = catMags.get(cat) ?? 0;
											const h = bh(mag, model.expMaxBar);
											if (h < 0.5) return null;
											yCursor -= h;
											const pct =
												catTotal > 0
													? Math.round((mag / catTotal) * 100)
													: 0;
											const segHov =
												hoverSeg?.i === i && hoverSeg.cat === cat;
											return (
												<rect
													key={cat}
													x={bx}
													y={yCursor}
													width={expBarW}
													height={h}
													fill={catColor(ci, nCats)}
													opacity={isSel || isHov || segHov ? 1 : 0.85}
													stroke={segHov ? "var(--text)" : "none"}
													strokeWidth={segHov ? 1.5 : 0}
													style={{ cursor: "pointer" }}
													onMouseEnter={() => setHoverSeg({ i, cat })}
													onMouseLeave={() => setHoverSeg(null)}
													onClick={() => onSelectMonth(m.month)}
													aria-label={`${cat}: ${formatMoneyNumber(mag)} (${pct}%)`}
												/>
											);
										});
									})()}

									{/* Month label */}
									<text
										x={midX(i)}
										y={BASELINE + 14}
										textAnchor="middle"
										fontSize={9.5}
										fontFamily="var(--font-mono)"
										fill={isSel ? "var(--rose)" : "var(--muted)"}
										fontWeight={isSel ? "600" : "400"}
									>
										{m.label}
									</text>

									{/* Total expense label */}
									<text
										x={midX(i)}
										y={BASELINE + 30}
										textAnchor="middle"
										fontSize={8.5}
										fontFamily="var(--font-mono)"
										fill="var(--rose)"
									>
										{formatMoneyNumber(model.realOuts[i] + model.fcOuts[i])}
									</text>
								</g>
							);
						})}

					{/* Balance / resultado line — caixa mode only */}
					{mode === "caixa" && (
						<>
							{/* Goal line: saldo ≥ 0 — drawn only when the year dips red (ADR-0031) */}
							{goal.shortfall && (
								<>
									<line
										x1={PAD.left}
										x2={W - PAD.right}
										y1={zeroY}
										y2={zeroY}
										stroke="var(--amber)"
										strokeWidth={1}
										strokeDasharray="5 4"
										opacity={0.55}
									/>
									<text
										x={W - PAD.right}
										y={zeroY - 4}
										textAnchor="end"
										fontSize={9}
										fill="var(--amber)"
									>
										meta · saldo ≥ 0
									</text>
								</>
							)}
							{/* Halo that lifts the balance line off the bars it crosses. */}
							<path
								d={linePath(model.balances)}
								fill="none"
								stroke="var(--bg)"
								strokeWidth={4.5}
								opacity={0.8}
							/>
							<path
								d={linePath(realLine)}
								fill="none"
								stroke="var(--purple)"
								strokeWidth={1.8}
							/>
							{fcLine.length > 1 && (
								<path
									d={linePath(fcLine, Math.max(0, firstFuture))}
									fill="none"
									stroke="var(--purple)"
									strokeWidth={1.5}
									strokeDasharray="4 3"
									opacity={0.6}
								/>
							)}
							{/* Active planning scenario (ADR-0037): dashed cyan saldo
							    line + shaded wedge vs the baseline projection. */}
							{scenarioBalances && (
								<ScenarioSaldoOverlay
									months={months}
									model={model}
									scenarioBalances={scenarioBalances}
									midX={midX}
								/>
							)}
							{model.balances.map((b, i) => (
								<circle
									key={months[i].month}
									cx={midX(i)}
									cy={cashY(b, model.cashMin, model.cashSpan)}
									r={3.2}
									fill={months[i].isFuture ? "var(--bg)" : "var(--purple)"}
									stroke={months[i].isFuture ? "var(--purple)" : "var(--bg)"}
									strokeWidth={1.2}
								/>
							))}
						</>
					)}
				</svg>

				{/* Click, drag and hover targets, aligned with the plot area. */}
				<div style={PLOT_INSET}>
				<ColumnOverlay
					months={months}
					selectedMonth={selectedMonth}
					onSelectMonth={onSelectMonth}
					onHover={setHover}
					onDropForecast={onDropForecast}
					interactive={!isExpensesMode}
				/>

				{/* Floating hover card: one per column, on top of the chart. */}
				{hover != null && hoverData[hover] && (
					<HoverCardShell index={hover} count={months.length}>
						{isExpensesMode ? (
							<ExpensesHoverCard d={hoverData[hover]} />
						) : (
							<CashHoverCard d={hoverData[hover]} />
						)}
					</HoverCardShell>
				)}

				{/* Per-segment card (expenses mode): one category + its top subs. */}
				{isExpensesMode && hoverSeg && (
					<HoverCardShell index={hoverSeg.i} count={months.length}>
						<SegmentHoverCard
							cat={hoverSeg.cat}
							color={catColor(
								categorySeries.categories.indexOf(hoverSeg.cat),
								categorySeries.categories.length,
							)}
							value={
								categorySeries.byMonth
									.get(months[hoverSeg.i].month)
									?.get(hoverSeg.cat) ?? 0
							}
							monthLabel={months[hoverSeg.i].label}
							subs={(
								subSeries.get(months[hoverSeg.i].month)?.get(hoverSeg.cat) ??
								[]
							).slice(0, 3)}
						/>
					</HoverCardShell>
				)}
				</div>
			</div>
			</div>
		</div>
	);
};

// ── Shared interaction overlay ─────────────────────────────────────────────

const ColumnOverlay = ({
	months,
	selectedMonth,
	onSelectMonth,
	onHover,
	onDropForecast,
	interactive,
}: {
	months: ReadonlyArray<ChartMonthView>;
	selectedMonth: string | null;
	onSelectMonth: (month: string) => void;
	onHover: (i: number | null) => void;
	onDropForecast: (forecastId: string, targetMonth: string) => void;
	/** When false (expenses-bars mode) the SVG segments own hover/click instead. */
	interactive: boolean;
}) => (
	<div
		style={{
			position: "absolute",
			inset: 0,
			display: "grid",
			gridTemplateColumns: `repeat(${months.length}, 1fr)`,
			pointerEvents: interactive ? "auto" : "none",
		}}
	>
		{months.map((m, i) => (
			<MonthColumn
				key={m.month}
				month={m.month}
				index={i}
				selected={m.month === selectedMonth}
				onSelect={() => onSelectMonth(m.month)}
				onHover={onHover}
				onDropForecast={onDropForecast}
			/>
		))}
	</div>
);

const MonthColumn = React.memo(({
	month,
	index,
	onSelect,
	onHover,
	onDropForecast,
}: {
	month: string;
	index: number;
	selected: boolean;
	onSelect: () => void;
	onHover: (i: number | null) => void;
	onDropForecast: (forecastId: string, targetMonth: string) => void;
}) => {
	const { dragging, hoverTargetId, registerTarget } = useDnd();
	const ref = useRef<HTMLDivElement>(null);

	useEffect(() => {
		return registerTarget({
			id: `month:${month}`,
			getRect: () => ref.current?.getBoundingClientRect() ?? null,
			onDrop: (payload) => {
				if (payload.kind === "forecast" && month < currentMonthKey()) return;
				if (payload.forecastId) onDropForecast(payload.forecastId, month);
			},
		});
	}, [month, registerTarget, onDropForecast]);

	const isBlockedForecastTarget =
		dragging?.kind === "forecast" && month < currentMonthKey();
	const isDropTarget =
		dragging != null &&
		!isBlockedForecastTarget &&
		hoverTargetId === `month:${month}`;

	return (
		<div
			ref={ref}
			onClick={onSelect}
			onMouseEnter={() => onHover(index)}
			onMouseLeave={() => onHover(null)}
			style={{
				cursor: "pointer",
				borderRadius: "var(--radius-sm)",
				outline: isDropTarget ? "2px solid var(--purple)" : "none",
				outlineOffset: -2,
				background: isDropTarget ? "rgba(109,74,255,0.10)" : "transparent",
				transition: "outline-color 100ms",
			}}
			aria-label={`select ${month}`}
		/>
	);
});


// ── Scenario saldo overlay (ADR-0037) ──────────────────────────────────────

/**
 * Dashed cyan line for the active scenario's projected saldo, plus a shaded
 * wedge between it and the baseline projection on the months where both
 * exist — the visual "cash freed / committed" gap.
 */
const ScenarioSaldoOverlay = ({
	months,
	model,
	scenarioBalances,
	midX,
}: {
	months: ReadonlyArray<ChartMonthView>;
	model: ChartModel;
	scenarioBalances: ReadonlyArray<number | null>;
	midX: (i: number) => number;
}) => {
	const y = (v: number) => cashY(v, model.cashMin, model.cashSpan);
	const points = months
		.map((m, i) => ({ i, value: scenarioBalances[i], isFuture: m.isFuture === 1 }))
		.filter((p): p is { i: number; value: number; isFuture: boolean } => p.value != null);
	if (points.length === 0) return null;

	const line = points
		.map((p, k) => `${k === 0 ? "M" : "L"} ${midX(p.i)} ${y(p.value)}`)
		.join(" ");

	// Wedge between baseline and scenario saldo across future months only.
	const wedgePoints = points.filter((p) => p.isFuture);
	const wedge =
		wedgePoints.length > 1
			? [
					...wedgePoints.map((p) => `${midX(p.i)},${y(model.balances[p.i])}`),
					...[...wedgePoints]
						.reverse()
						.map((p) => `${midX(p.i)},${y(p.value)}`),
				].join(" ")
			: null;

	return (
		<>
			{wedge && <polygon points={wedge} fill="var(--cyan)" opacity={0.12} />}
			<path
				d={line}
				fill="none"
				stroke="var(--cyan)"
				strokeWidth={1.5}
				strokeDasharray="6 3"
				opacity={0.85}
			/>
			{points.map((p) => (
				<circle
					key={months[p.i].month}
					cx={midX(p.i)}
					cy={y(p.value)}
					r={2}
					fill="var(--cyan)"
					opacity={0.85}
				/>
			))}
		</>
	);
};
