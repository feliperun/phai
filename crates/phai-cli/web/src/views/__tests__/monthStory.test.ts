/**
 * Unit tests for the month headline: the cash summary and the sentences and
 * figures told from it.
 *
 * Arithmetic must run in exact cents (no float drift) and the headline balance
 * must follow realized-vs-projected rules by `when`.
 */
import { describe, it, expect } from "vitest";
import { averageSpend, cashSummary, monthStory } from "../cash/monthStory";
import type { ChartMonthView } from "../types";

const makeMonth = (
	overrides: Partial<ChartMonthView> & { month: string },
): ChartMonthView => ({
	label: `${overrides.month.slice(5)}/${overrides.month.slice(2, 4)}`,
	month: overrides.month,
	inflows: overrides.inflows ?? "0",
	outflows: overrides.outflows ?? "0",
	forecastInflowsRemaining: overrides.forecastInflowsRemaining ?? "0",
	forecastOutflowsRemaining: overrides.forecastOutflowsRemaining ?? "0",
	closingBalance: overrides.closingBalance ?? "0",
	projectedClosingBalance: overrides.projectedClosingBalance ?? "0",
	isFuture: overrides.isFuture ?? 0,
});

describe("cashSummary", () => {
	it("sums realized + forecast for entradas and saídas", () => {
		const row = makeMonth({
			month: "2026-06",
			inflows: "1000.00",
			forecastInflowsRemaining: "200.00",
			outflows: "-300.00",
			forecastOutflowsRemaining: "-100.00",
			closingBalance: "5000.00",
			projectedClosingBalance: "5500.00",
		});
		const s = cashSummary(row, "current");
		expect(s.entradas).toBe(1200);
		expect(s.saidas).toBe(400);
		expect(s.resultado).toBe(800);
		expect(s.saldo).toBe(5000); // current → realized closing
		expect(s.projetado).toBe(5500);
		expect(s.positive).toBe(true);
	});

	it("uses projected closing balance as headline for future months", () => {
		const row = makeMonth({
			month: "2026-12",
			closingBalance: "0",
			projectedClosingBalance: "8200.00",
			isFuture: 1,
		});
		const s = cashSummary(row, "future");
		expect(s.saldo).toBe(8200);
		expect(s.projetado).toBe(8200);
	});

	it("uses realized closing balance as headline for past months", () => {
		const row = makeMonth({
			month: "2026-01",
			closingBalance: "3100.00",
			projectedClosingBalance: "3100.00",
		});
		expect(cashSummary(row, "past").saldo).toBe(3100);
	});

	it("flags a negative month when saídas exceed entradas", () => {
		const row = makeMonth({
			month: "2026-06",
			inflows: "500.00",
			outflows: "-900.00",
		});
		const s = cashSummary(row, "current");
		expect(s.resultado).toBe(-400);
		expect(s.positive).toBe(false);
	});

	it("computes sums in exact cents (no float drift)", () => {
		const row = makeMonth({
			month: "2026-06",
			inflows: "0.10",
			forecastInflowsRemaining: "0.20",
			outflows: "-0.10",
		});
		const s = cashSummary(row, "current");
		expect(s.entradas).toBe(0.3);
		expect(s.saidas).toBe(0.1);
		expect(s.resultado).toBeCloseTo(0.2, 10);
	});
});

/** Intl puts a no-break space after "R$"; the assertions read better without. */
const plain = (text: string) => text.replace(/\u00a0/g, " ");

const story = (
	row: Partial<ChartMonthView> & { month: string },
	when: "past" | "current" | "future",
	average: number | null = null,
) => {
	const s = monthStory(makeMonth(row), when, average);
	return {
		headline: plain(s.headline),
		detail: plain(s.detail),
		figure: (id: string) => {
			const f = s.figures.find((x) => x.id === id);
			if (!f) throw new Error(`no figure ${id}`);
			return { ...f, note: plain(f.note) };
		},
	};
};

describe("monthStory", () => {
	const current = {
		month: "2026-06",
		inflows: "5000.00",
		outflows: "-3000.00",
		forecastInflowsRemaining: "1200.50",
		forecastOutflowsRemaining: "-700.00",
		closingBalance: "4000.00",
		projectedClosingBalance: "4500.50",
	};

	it("concludes the current month counting what is still to come", () => {
		const s = story(current, "current");
		expect(s.headline).toBe("Junho deve fechar com sobra de R$ 2.501.");
		expect(s.detail).toBe("As contas devem terminar o mês com R$ 4.501.");
	});

	it("separates what already happened from what is still to come", () => {
		const s = story(current, "current");
		expect(s.figure("in")).toMatchObject({
			label: "Entrou até hoje",
			value: 5000,
			note: "ainda deve entrar R$ 1.200,50",
		});
		expect(s.figure("out")).toMatchObject({
			value: 3000,
			note: "ainda deve sair R$ 700,00",
		});
		expect(s.figure("net")).toMatchObject({ value: 2500.5, tone: "surplus" });
		expect(s.figure("cash").value).toBe(4000);
	});

	it("tells a finished month in the past, compared with the others", () => {
		const s = story(
			{
				month: "2026-05",
				inflows: "4000.00",
				outflows: "-4900.00",
				closingBalance: "1100.00",
			},
			"past",
			3800,
		);
		expect(s.headline).toBe("Maio fechou faltando R$ 900.");
		expect(s.detail).toBe("As contas terminaram o mês com R$ 1.100.");
		expect(s.figure("out").note).toBe("média dos outros meses: R$ 3.800");
		expect(s.figure("net")).toMatchObject({
			label: "Falta no mês",
			value: 900,
			tone: "shortfall",
		});
	});

	it("speaks of a future month as a forecast", () => {
		const s = story(
			{
				month: "2026-07",
				forecastInflowsRemaining: "1000.00",
				forecastOutflowsRemaining: "-1000.20",
				projectedClosingBalance: "900.00",
			},
			"future",
		);
		expect(s.headline).toBe("Julho deve fechar no zero a zero.");
		expect(s.figure("in").label).toBe("Deve entrar");
		expect(s.figure("cash").value).toBe(900);
	});
});

describe("averageSpend", () => {
	const months = [
		makeMonth({ month: "2026-03", outflows: "-100.00" }),
		makeMonth({ month: "2026-04", outflows: "-300.00" }),
		makeMonth({ month: "2026-05", outflows: "-50.00" }),
	];

	it("averages finished months, without the one on screen", () => {
		expect(averageSpend(months, "2026-05", "2026-05")).toBe(200);
		expect(averageSpend(months, "2026-05", "2026-04")).toBe(100);
	});

	it("is null when there is nothing to compare with", () => {
		expect(averageSpend(months, "2026-03", "2026-03")).toBeNull();
	});
});
