import { formatMoneyNumber, formatMoneyRounded, toCents } from "../../lib/format";
import type { ChartMonthView } from "../types";

/**
 * The month told the way the household's printed report tells it: one sentence
 * with the conclusion, then four figures that each explain themselves. Pure, so
 * the wording is tested without rendering.
 */

export type CashWhen = "past" | "current" | "future";

export interface CashSummary {
	entradas: number;
	saidas: number;
	resultado: number;
	/** Headline balance: realized closing for past/current, projected for future. */
	saldo: number;
	/** Projected end-of-month balance (always projectedClosingBalance). */
	projetado: number;
	/** resultado >= 0: the month's net is in the black. */
	positive: boolean;
}

/**
 * Derive the cash summary for a month. Arithmetic runs in integer cents
 * (`toCents`) so income/expense sums never drift; the server-computed string
 * totals are the source of truth.
 */
export function cashSummary(row: ChartMonthView, when: CashWhen): CashSummary {
	const entradasCents =
		toCents(row.inflows) + toCents(row.forecastInflowsRemaining);
	const saidasCents =
		Math.abs(toCents(row.outflows)) +
		Math.abs(toCents(row.forecastOutflowsRemaining));
	const resultadoCents = entradasCents - saidasCents;
	const saldoCents = toCents(
		when === "future" ? row.projectedClosingBalance : row.closingBalance,
	);
	return {
		entradas: entradasCents / 100,
		saidas: saidasCents / 100,
		resultado: resultadoCents / 100,
		saldo: saldoCents / 100,
		projetado: toCents(row.projectedClosingBalance) / 100,
		positive: resultadoCents >= 0,
	};
}

export type FigureTone = "inflow" | "outflow" | "surplus" | "shortfall" | "cash";

export interface MonthFigure {
	id: "in" | "out" | "net" | "cash";
	label: string;
	value: number;
	tone: FigureTone;
	note: string;
}

export interface MonthStory {
	headline: string;
	detail: string;
	figures: MonthFigure[];
}

const MONTH_NAME = new Intl.DateTimeFormat("pt-BR", { month: "long" });

const monthName = (month: string): string => {
	const [y, m] = month.split("-").map(Number);
	if (!y || !m) return month;
	const name = MONTH_NAME.format(new Date(y, m - 1, 1));
	return name.charAt(0).toUpperCase() + name.slice(1);
};

/** Mean monthly spend of the finished months, leaving out `except`. */
export function averageSpend(
	months: ReadonlyArray<ChartMonthView>,
	currentMonth: string,
	except: string,
): number | null {
	const finished = months.filter(
		(m) => m.month < currentMonth && m.month !== except,
	);
	if (finished.length === 0) return null;
	const cents = finished.reduce((sum, m) => sum + Math.abs(toCents(m.outflows)), 0);
	return cents / finished.length / 100;
}

const headlineFor = (row: ChartMonthView, when: CashWhen, net: number): string => {
	const closes = when === "past" ? "fechou" : "deve fechar";
	const name = monthName(row.month);
	if (Math.round(net) === 0) return `${name} ${closes} no zero a zero.`;
	const amount = formatMoneyRounded(Math.abs(net));
	return net > 0
		? `${name} ${closes} com sobra de ${amount}.`
		: `${name} ${closes} faltando ${amount}.`;
};

const detailFor = (when: CashWhen, s: CashSummary): string => {
	if (when === "past") {
		return `As contas terminaram o mês com ${formatMoneyRounded(s.saldo)}.`;
	}
	return `As contas devem terminar o mês com ${formatMoneyRounded(s.projetado)}.`;
};

/** What is still to come, or how the figure compares once nothing is. */
const pendingNote = (verb: string, remaining: number, otherwise: string): string =>
	remaining > 0
		? `ainda deve ${verb} ${formatMoneyNumber(remaining)}`
		: otherwise;

const spendNote = (average: number | null): string =>
	average == null
		? "compra no cartão conta no mês em que a fatura é paga"
		: `média dos outros meses: ${formatMoneyRounded(average)}`;

const flowFigures = (
	row: ChartMonthView,
	when: CashWhen,
	s: CashSummary,
	average: number | null,
): MonthFigure[] => {
	const remainingIn = toCents(row.forecastInflowsRemaining) / 100;
	const remainingOut = Math.abs(toCents(row.forecastOutflowsRemaining)) / 100;
	if (when === "current") {
		return [
			{
				id: "in",
				label: "Entrou até hoje",
				value: toCents(row.inflows) / 100,
				tone: "inflow",
				note: pendingNote("entrar", remainingIn, "nada mais previsto para entrar"),
			},
			{
				id: "out",
				label: "Saiu até hoje",
				value: Math.abs(toCents(row.outflows)) / 100,
				tone: "outflow",
				note: pendingNote("sair", remainingOut, spendNote(average)),
			},
		];
	}
	const future = when === "future";
	return [
		{
			id: "in",
			label: future ? "Deve entrar" : "Entrou",
			value: s.entradas,
			tone: "inflow",
			note: future ? "salários e outras entradas previstas" : "salários e outras entradas",
		},
		{
			id: "out",
			label: future ? "Deve sair" : "Saiu",
			value: s.saidas,
			tone: "outflow",
			note: spendNote(average),
		},
	];
};

const cashLabel: Record<CashWhen, string> = {
	past: "Em conta no fim do mês",
	current: "Em conta hoje",
	future: "Em conta no fim do mês",
};

export function monthStory(
	row: ChartMonthView,
	when: CashWhen,
	average: number | null,
): MonthStory {
	const s = cashSummary(row, when);
	const expected = when === "past" ? "" : " prevista";
	return {
		headline: headlineFor(row, when, s.resultado),
		detail: detailFor(when, s),
		figures: [
			...flowFigures(row, when, s, average),
			{
				id: "net",
				label: s.positive ? `Sobra${expected} no mês` : `Falta${expected} no mês`,
				value: Math.abs(s.resultado),
				tone: s.positive ? "surplus" : "shortfall",
				note:
					when === "current"
						? "entradas menos saídas, já com o que falta acontecer"
						: "entradas menos saídas",
			},
			{
				id: "cash",
				label: cashLabel[when],
				value: s.saldo,
				tone: "cash",
				note: when === "past" ? "soma das contas correntes" : "previsão para o último dia",
			},
		],
	};
}
