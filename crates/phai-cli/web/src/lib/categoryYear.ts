import { NO_CATEGORY } from "./categoryName";
import {
	effectiveCategory,
	parseCategory,
	type ReviewOverlay,
	type TxView,
} from "./derivations";
import { isNegative, toCents } from "./format";

/**
 * Where the money went, month by month: the year's spend per category and
 * subcategory. Counts what the chart counts (every outflow in its cash month),
 * so each column adds up to that month's bar.
 */

export interface CategoryYearRow {
	/** Category id: "moradia" for a parent, "moradia:energia" for a sub. */
	id: string;
	/** Slug to name the row with: the parent, or the sub without its parent. */
	slug: string;
	/** Spend per month, aligned with {@link CategoryYear.months}. */
	byMonth: number[];
	total: number;
	/** Mean of the finished months; null when none has finished. */
	average: number | null;
	/** Fraction (0 to 1) of the year's spend. */
	share: number;
	/** Subcategories, biggest first. Empty when the parent is not split. */
	subs: CategoryYearRow[];
}

export interface CategoryYear {
	months: string[];
	rows: CategoryYearRow[];
	total: CategoryYearRow;
}

type Cents = number[];

const addTo = (target: Map<string, Cents>, key: string, size: number, i: number, cents: number) => {
	const row = target.get(key) ?? new Array<number>(size).fill(0);
	row[i] += cents;
	target.set(key, row);
};

export function categoryYear(
	transactions: ReadonlyArray<TxView>,
	overlay: Map<string, ReviewOverlay>,
	months: ReadonlyArray<string>,
	currentMonth: string,
): CategoryYear {
	const size = months.length;
	const index = new Map(months.map((m, i) => [m, i]));
	const parents = new Map<string, Cents>();
	const subs = new Map<string, Map<string, Cents>>();
	const all = new Array<number>(size).fill(0);

	for (const tx of transactions) {
		const i = index.get(tx.month);
		if (i == null || !isNegative(tx.amount)) continue;
		const cents = Math.abs(toCents(tx.amount));
		const { parent, sub } = parseCategory(effectiveCategory(tx, overlay));
		all[i] += cents;
		addTo(parents, parent, size, i, cents);
		const own = subs.get(parent) ?? new Map<string, Cents>();
		addTo(own, sub ?? "", size, i, cents);
		subs.set(parent, own);
	}

	const sum = (cents: Cents) => cents.reduce((a, b) => a + b, 0);
	const yearCents = sum(all);
	const finished = months.flatMap((m, i) => (m < currentMonth ? [i] : []));
	const toRow = (id: string, slug: string, cents: Cents): CategoryYearRow => ({
		id,
		slug,
		byMonth: cents.map((c) => c / 100),
		total: sum(cents) / 100,
		average:
			finished.length > 0
				? sum(finished.map((i) => cents[i])) / finished.length / 100
				: null,
		share: yearCents > 0 ? sum(cents) / yearCents : 0,
		subs: [],
	});
	const biggestFirst = (a: CategoryYearRow, b: CategoryYearRow) => b.total - a.total;

	const rows = [...parents].map(([parent, cents]) => {
		const own = subs.get(parent) ?? new Map<string, Cents>();
		// A parent whose spend is all unsplit has nothing to open.
		const split = own.size > 1 || !own.has("");
		return {
			...toRow(parent, parent, cents),
			subs: split
				? [...own]
						.map(([sub, c]) =>
							toRow(`${parent}:${sub || NO_CATEGORY}`, sub || "geral", c),
						)
						.sort(biggestFirst)
				: [],
		};
	});

	return {
		months: [...months],
		rows: rows.sort(biggestFirst),
		total: toRow("", "", all),
	};
}

/**
 * Forecasts the month's category board may add to what was spent. Only a future
 * month has any: by the time a month runs, its budgets are already being spent
 * and adding both would count the money twice. A card bill never enters, since
 * it is its own purchases.
 */
export const boardForecasts = <
	T extends { metadataJson: Record<string, unknown> },
>(
	forecasts: ReadonlyArray<T>,
	isFuture: boolean,
): T[] =>
	isFuture
		? forecasts.filter((f) => f.metadataJson.source !== "card-open-bill")
		: [];
