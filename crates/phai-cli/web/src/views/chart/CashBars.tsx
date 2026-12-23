import {
	BASELINE,
	PAD,
	W,
	cashTicks,
	cashY,
	type ChartModel,
	type ScenarioBarDelta,
} from "./model";
import { formatThousands } from "../../lib/format";

/** Pattern ids of the hatched "still to come" part of each bar. */
const HATCH = { inflow: "hatch-inflow", outflow: "hatch-outflow" } as const;
type Flow = keyof typeof HATCH;

const colorOf = (flow: Flow) => `var(--${flow})`;

/** Hatch fills. Rendered once inside the chart's `<defs>`. */
export const FlowHatches = () => (
	<>
		{(Object.keys(HATCH) as Flow[]).map((flow) => (
			<pattern
				key={flow}
				id={HATCH[flow]}
				width={4}
				height={4}
				patternUnits="userSpaceOnUse"
				patternTransform="rotate(45)"
			>
				<rect width={4} height={4} fill="var(--bg)" />
				<rect width={1.6} height={4} fill={colorOf(flow)} />
			</pattern>
		))}
	</>
);

/** Horizontal scale lines with their amounts, behind the bars. */
export const CashGrid = ({ model }: { model: ChartModel }) => (
	<>
		{cashTicks(model.cashMin, model.cashSpan).map((tick) => {
			const y = cashY(tick, model.cashMin, model.cashSpan);
			return (
				<g key={tick}>
					<line
						x1={PAD.left}
						x2={W - PAD.right}
						y1={y}
						y2={y}
						stroke={tick === 0 ? "var(--muted2)" : "var(--border)"}
						strokeWidth={0.7}
					/>
					<text
						x={PAD.left - 6}
						y={y + 3}
						textAnchor="end"
						fontSize={8.5}
						fill="var(--muted)"
					>
						{formatThousands(tick)}
					</text>
				</g>
			);
		})}
	</>
);

/** Rectangle standing on `yBottom`, rounded only at the data end. */
const Column = ({
	x,
	yTop,
	yBottom,
	width,
	fill,
	stroke,
	opacity,
}: {
	x: number;
	yTop: number;
	yBottom: number;
	width: number;
	fill: string;
	stroke?: string;
	opacity?: number;
}) => {
	const h = yBottom - yTop;
	if (h <= 0.5) return null;
	const r = Math.min(3, h, width / 2);
	return (
		<path
			d={`M ${x} ${yBottom} V ${yTop + r} Q ${x} ${yTop} ${x + r} ${yTop} H ${x + width - r} Q ${x + width} ${yTop} ${x + width} ${yTop + r} V ${yBottom} Z`}
			fill={fill}
			stroke={stroke}
			strokeWidth={stroke ? 0.8 : undefined}
			opacity={opacity}
		/>
	);
};

/**
 * One month's flow: what happened in solid, what is still to come hatched on
 * top of it, and in teal what the active scenario would add (ADR-0037).
 */
const FlowBar = ({
	flow,
	model,
	x,
	width,
	realized,
	expected,
	scenarioExtra,
}: {
	flow: Flow;
	model: ChartModel;
	x: number;
	width: number;
	realized: number;
	expected: number;
	scenarioExtra: number;
}) => {
	const y = (v: number) => cashY(v, model.cashMin, model.cashSpan);
	const total = realized + expected;
	return (
		<>
			<Column
				x={x}
				width={width}
				yBottom={y(0)}
				yTop={y(realized)}
				fill={colorOf(flow)}
			/>
			<Column
				x={x}
				width={width}
				yBottom={y(realized)}
				yTop={y(total)}
				fill={`url(#${HATCH[flow]})`}
				stroke={colorOf(flow)}
			/>
			<Column
				x={x}
				width={width}
				yBottom={y(total)}
				yTop={y(total + scenarioExtra)}
				fill="var(--cyan)"
				opacity={0.5}
			/>
		</>
	);
};

/** The two bars of month `i`, side by side so their heights compare directly. */
export const MonthBars = ({
	model,
	i,
	center,
	slot,
	scenarioDelta,
}: {
	model: ChartModel;
	i: number;
	center: number;
	slot: number;
	scenarioDelta: ScenarioBarDelta | null;
}) => {
	const width = Math.min(20, slot * 0.3);
	return (
		<>
			<FlowBar
				flow="inflow"
				model={model}
				x={center - width - 1}
				width={width}
				realized={model.realIns[i]}
				expected={model.fcIns[i]}
				scenarioExtra={scenarioDelta?.extraIn ?? 0}
			/>
			<FlowBar
				flow="outflow"
				model={model}
				x={center + 1}
				width={width}
				realized={model.realOuts[i]}
				expected={model.fcOuts[i]}
				scenarioExtra={scenarioDelta?.extraOut ?? 0}
			/>
		</>
	);
};

/** Month name and its result, under the bars. */
export const MonthAxisLabel = ({
	x,
	label,
	net,
	selected,
}: {
	x: number;
	label: string;
	net: number;
	selected: boolean;
}) => (
	<>
		<text
			x={x}
			y={BASELINE + 16}
			textAnchor="middle"
			fontSize={10}
			fill={selected ? "var(--text)" : "var(--muted)"}
			fontWeight={selected ? 700 : 400}
		>
			{label}
		</text>
		<text
			x={x}
			y={BASELINE + 31}
			textAnchor="middle"
			fontSize={10}
			fontWeight={600}
			fill={net >= 0 ? "var(--green)" : "var(--rose)"}
		>
			{net >= 0 ? "+" : "−"}
			{formatThousands(Math.abs(net), 1)}
		</text>
	</>
);

const LEGEND_SWATCH = { width: 11, height: 11, borderRadius: 2, flex: "none" };

/** Year totals doubling as the chart's legend. */
export const CashLegend = ({
	year,
	inflow,
	outflow,
	money,
}: {
	year: number;
	inflow: number;
	outflow: number;
	money: (value: number) => string;
}) => {
	const net = inflow - outflow;
	const item = { display: "inline-flex", alignItems: "center", gap: 6 };
	const value = { color: "var(--text)", fontWeight: 600 };
	return (
		<>
			<strong style={{ color: "var(--text)", fontSize: 15 }}>{year}</strong>
			<span style={item}>
				<span style={{ ...LEGEND_SWATCH, background: "var(--inflow)" }} />
				entradas <span style={value}>{money(inflow)}</span>
			</span>
			<span style={item}>
				<span style={{ ...LEGEND_SWATCH, background: "var(--outflow)" }} />
				saídas <span style={value}>{money(outflow)}</span>
			</span>
			<span style={item}>
				<span
					style={{
						...LEGEND_SWATCH,
						border: "1px solid var(--muted)",
						background:
							"repeating-linear-gradient(45deg, var(--muted) 0 1.5px, var(--bg) 1.5px 4px)",
					}}
				/>
				previsto
			</span>
			<span style={item}>
				<span
					style={{ width: 16, borderTop: "2px solid var(--purple)", flex: "none" }}
				/>
				em conta no fim do mês
			</span>
			<span style={{ marginLeft: "auto" }}>
				{net >= 0 ? "sobra no ano" : "falta no ano"}{" "}
				<span
					style={{ fontWeight: 600, color: net >= 0 ? "var(--green)" : "var(--rose)" }}
				>
					{money(Math.abs(net))}
				</span>
			</span>
		</>
	);
};
