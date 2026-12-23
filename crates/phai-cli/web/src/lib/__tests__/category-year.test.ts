/**
 * The year-by-category table: its columns must add up to the chart's bars, and
 * its average must not be dragged down by the month still running.
 */
import { describe, expect, it } from "vitest";
import { boardForecasts, categoryYear } from "../categoryYear";
import { categoryName } from "../categoryName";
import type { TxView } from "../derivations";

const tx = (month: string, categoryId: string | null, amount: string): TxView =>
	({
		id: `${month}:${categoryId}:${amount}`,
		month,
		categoryId,
		amount,
	}) as TxView;

const MONTHS = ["2026-04", "2026-05", "2026-06"];
const table = (txs: TxView[], overlay = new Map()) =>
	categoryYear(txs, overlay, MONTHS, "2026-06");

describe("categoryYear", () => {
	const year = table([
		tx("2026-04", "moradia:aluguel", "-1000.10"),
		tx("2026-04", "moradia:energia", "-200.20"),
		tx("2026-05", "moradia:aluguel", "-1000.10"),
		tx("2026-05", "lazer", "-50.00"),
		tx("2026-06", "moradia:aluguel", "-300.00"),
		// Income and months outside the table never count as spend.
		tx("2026-05", "receitas:salario", "9000.00"),
		tx("2025-12", "moradia:aluguel", "-1000.10"),
	]);

	it("adds each month up to the total row, in exact cents", () => {
		expect(year.total.byMonth).toEqual([1200.3, 1050.1, 300]);
		expect(year.total.total).toBe(2550.4);
	});

	it("puts the biggest category first and splits it", () => {
		expect(year.rows.map((r) => r.id)).toEqual(["moradia", "lazer"]);
		expect(year.rows[0].byMonth).toEqual([1200.3, 1000.1, 300]);
		expect(year.rows[0].subs.map((s) => s.id)).toEqual([
			"moradia:aluguel",
			"moradia:energia",
		]);
	});

	it("leaves a category without subcategories closed", () => {
		expect(year.rows[1].subs).toEqual([]);
	});

	it("averages finished months only", () => {
		expect(year.total.average).toBeCloseTo((1200.3 + 1050.1) / 2, 2);
		expect(year.rows[1].average).toBe(25);
	});

	it("measures the share against the whole year", () => {
		expect(year.rows.reduce((s, r) => s + r.share, 0)).toBeCloseTo(1, 10);
	});

	it("uses a correction made in the app before the stored category", () => {
		const row = tx("2026-04", "compras", "-80.00");
		const fixed = table([row], new Map([[row.id, { categoryId: "vestuario:infantil" }]]));
		expect(fixed.rows.map((r) => r.id)).toEqual(["vestuario"]);
	});

	it("groups what has no category instead of dropping it", () => {
		expect(table([tx("2026-04", null, "-10.00")]).total.total).toBe(10);
	});
});

describe("boardForecasts", () => {
	const budget = { metadataJson: {} };
	const bill = { metadataJson: { source: "card-open-bill" } };

	it("adds nothing to a month already being spent", () => {
		expect(boardForecasts([budget, bill], false)).toEqual([]);
	});

	it("shows a future month without the bill, which is its own purchases", () => {
		expect(boardForecasts([budget, bill], true)).toEqual([budget]);
	});
});

describe("categoryName", () => {
	it("writes slugs as names", () => {
		expect(categoryName("alimentacao")).toBe("Alimentação");
		expect(categoryName("dia-a-dia")).toBe("Dia a dia");
		expect(categoryName("—")).toBe("Sem categoria");
	});
});
