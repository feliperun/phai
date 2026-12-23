import { useEffect, useState } from "react";
import { api, type AccountRow } from "../../bridge/api";
import { formatMoney } from "../../lib/format";

/**
 * Per-checking-account balances inside the "Em conta hoje" card. The card
 * shows the total; this breaks it down by account (the `bank` accounts), so a
 * shared household can see "how much is in each account", not just the sum.
 */
export const AccountBalances = () => {
	const [accounts, setAccounts] = useState<AccountRow[]>([]);

	useEffect(() => {
		let live = true;
		api
			.accounts()
			.then((r) => live && setAccounts(r.rows))
			.catch(() => {});
		return () => {
			live = false;
		};
	}, []);

	// Pluggy types checking/savings as "bank"; legacy/local data may use
	// "checking". Match both (mirrors phai_core::models::is_checking_account_type).
	const checking = accounts.filter(
		(a) =>
			(a.accountType === "bank" || a.accountType === "checking") &&
			a.balance != null,
	);
	if (checking.length === 0) return null;

	return (
		<>
			{checking.map((a) => (
				<div
					key={a.id}
					title={a.label}
					style={{
						display: "flex",
						flexWrap: "wrap",
						justifyContent: "space-between",
						columnGap: 8,
					}}
				>
					<span
						style={{
							overflow: "hidden",
							textOverflow: "ellipsis",
							whiteSpace: "nowrap",
						}}
					>
						{a.label}
					</span>
					<span
						style={{
							color: Number(a.balance) >= 0 ? "var(--text)" : "var(--rose)",
							fontVariantNumeric: "tabular-nums",
							whiteSpace: "nowrap",
						}}
					>
						{formatMoney(a.balance)}
					</span>
				</div>
			))}
		</>
	);
};
