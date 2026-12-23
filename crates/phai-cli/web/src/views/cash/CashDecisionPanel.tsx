import type { CSSProperties, ReactNode } from "react";
import { CountMoney } from "../../components/ui";
import { monthTheme } from "../../lib/monthTheme";
import type { ChartMonthView } from "../types";
import {
	monthStory,
	type CashWhen,
	type FigureTone,
	type MonthFigure,
} from "./monthStory";

const MONTH_LABEL_FMT = new Intl.DateTimeFormat("pt-BR", {
	month: "long",
	year: "numeric",
});

/** "2026-07" → "Julho de 2026" for the themed month label. */
const monthLabel = (month: string): string => {
	const [y, m] = month.split("-").map(Number);
	if (!y || !m) return month;
	const s = MONTH_LABEL_FMT.format(new Date(y, m - 1, 1));
	return s.charAt(0).toUpperCase() + s.slice(1);
};

// Ghost arrows inside the grouped month-selector pill — the pill carries the
// border; the arrows stay quiet until hovered.
const monthNavBtn = (enabled: boolean): CSSProperties => ({
	border: "none",
	borderRadius: "var(--radius-full)",
	background: "transparent",
	color: enabled ? "var(--muted)" : "var(--muted2)",
	width: 24,
	height: 24,
	display: "inline-flex",
	alignItems: "center",
	justifyContent: "center",
	fontSize: 15,
	lineHeight: 1,
	cursor: enabled ? "pointer" : "default",
	opacity: enabled ? 1 : 0.35,
	padding: 0,
});

/** Accent of each figure. The number itself stays in ink; the edge carries it. */
const TONE_COLOR: Record<FigureTone, string> = {
	inflow: "var(--inflow)",
	outflow: "var(--outflow)",
	surplus: "var(--green)",
	shortfall: "var(--rose)",
	cash: "var(--purple)",
};

/** Surplus and shortfall also carry a shape, so they never rely on color. */
const TONE_MARK: Partial<Record<FigureTone, string>> = {
	surplus: "▲",
	shortfall: "▼",
};

/**
 * The headline band above the chart, in the shape of the household's printed
 * report: the month's conclusion in one sentence, then four figures that each
 * say what they count.
 */
export const CashDecisionPanel = ({
	row,
	when,
	averageSpend,
	accounts,
	onStepMonth,
	canStepPrev = false,
	canStepNext = false,
}: {
	row: ChartMonthView;
	when: CashWhen;
	/** Mean spend of the other finished months, or null when there are none. */
	averageSpend: number | null;
	/** Per-account breakdown, shown under the current balance. */
	accounts?: ReactNode;
	/** Step the selected month by -1 / +1 (arrows next to the themed month). */
	onStepMonth?: (dir: -1 | 1) => void;
	canStepPrev?: boolean;
	canStepNext?: boolean;
}) => {
	const story = monthStory(row, when, averageSpend);
	return (
		<div style={{ paddingBottom: 4 }}>
			<MonthPill
				month={row.month}
				onStepMonth={onStepMonth}
				canStepPrev={canStepPrev}
				canStepNext={canStepNext}
			/>
			<h1
				style={{
					fontFamily: "var(--font-display)",
					fontSize: "clamp(1.45rem, 3vw, 2rem)",
					fontWeight: 700,
					letterSpacing: "-0.02em",
					lineHeight: 1.15,
					margin: "14px 0 4px",
					textWrap: "balance",
				}}
			>
				{story.headline}
			</h1>
			<p style={{ margin: "0 0 16px", fontSize: 15, color: "var(--muted)" }}>
				{story.detail}
			</p>
			<div
				style={{
					display: "grid",
					gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 155px), 1fr))",
					gap: 10,
				}}
			>
				{story.figures.map((f) => (
					<FigureCard key={f.id} figure={f}>
						{f.id === "cash" && when === "current" ? accounts : null}
					</FigureCard>
				))}
			</div>
		</div>
	);
};

const FigureCard = ({
	figure,
	children,
}: {
	figure: MonthFigure;
	/** Replaces the note when present. */
	children?: ReactNode;
}) => {
	const color = TONE_COLOR[figure.tone];
	const mark = TONE_MARK[figure.tone];
	return (
		<div
			style={{
				background: "var(--card)",
				border: "1px solid var(--border)",
				borderLeft: `4px solid ${color}`,
				borderRadius: "var(--radius-md)",
				padding: "12px 14px",
				minWidth: 0,
			}}
		>
			<div style={{ fontSize: 13, color: "var(--muted)", lineHeight: 1.3 }}>
				{figure.label}
			</div>
			<div
				style={{
					display: "flex",
					alignItems: "baseline",
					gap: 6,
					fontSize: "clamp(1.1rem, 2vw, 1.5rem)",
					lineHeight: 1.35,
					whiteSpace: "nowrap",
				}}
			>
				{mark && (
					<span aria-hidden style={{ color, fontSize: "0.65em" }}>
						{mark}
					</span>
				)}
				<CountMoney
					value={figure.value}
					style={{
						fontFamily: "var(--font-display)",
						fontWeight: 700,
						letterSpacing: "-0.01em",
						color: figure.value < 0 ? "var(--rose)" : "var(--text)",
					}}
				/>
			</div>
			<div style={{ fontSize: 13, color: "var(--muted)", lineHeight: 1.4 }}>
				{children ?? figure.note}
			</div>
		</div>
	);
};

const MonthPill = ({
	month,
	onStepMonth,
	canStepPrev,
	canStepNext,
}: {
	month: string;
	onStepMonth?: (dir: -1 | 1) => void;
	canStepPrev: boolean;
	canStepNext: boolean;
}) => {
	const theme = monthTheme(month);
	return (
		<span
			style={{
				display: "inline-flex",
				alignItems: "center",
				gap: 2,
				border: "1px solid var(--border)",
				borderRadius: "var(--radius-full)",
				background: "var(--card)",
				padding: "3px 6px",
			}}
		>
			{onStepMonth && (
				<button
					type="button"
					aria-label="mês anterior"
					title="mês anterior (Alt+←)"
					disabled={!canStepPrev}
					onClick={() => onStepMonth(-1)}
					style={monthNavBtn(canStepPrev)}
				>
					‹
				</button>
			)}
			<span
				style={{
					display: "inline-flex",
					alignItems: "center",
					gap: 7,
					padding: "0 8px",
				}}
			>
				<span
					aria-hidden
					title={theme.season}
					style={{ fontSize: "0.95rem", lineHeight: 1 }}
				>
					{theme.glyph}
				</span>
				<span
					style={{
						fontFamily: "var(--font-display)",
						fontSize: "0.98rem",
						fontWeight: 600,
						letterSpacing: "-0.01em",
						borderBottom: `2px solid ${theme.accent}`,
						paddingBottom: 1,
						whiteSpace: "nowrap",
					}}
				>
					{monthLabel(month)}
				</span>
			</span>
			{onStepMonth && (
				<button
					type="button"
					aria-label="próximo mês"
					title="próximo mês (Alt+→)"
					disabled={!canStepNext}
					onClick={() => onStepMonth(1)}
					style={monthNavBtn(canStepNext)}
				>
					›
				</button>
			)}
		</span>
	);
};
