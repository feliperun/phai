/**
 * Readable names for category ids, which are accent-free slugs
 * ("alimentacao:dia-a-dia"). Words not listed keep their spelling.
 */
const ACCENTED: Record<string, string> = {
	acessorios: "acessórios",
	agua: "água",
	alimentacao: "alimentação",
	almoco: "almoço",
	combustivel: "combustível",
	condominio: "condomínio",
	cosmeticos: "cosméticos",
	criancas: "crianças",
	doacoes: "doações",
	educacao: "educação",
	eletronicos: "eletrônicos",
	farmacia: "farmácia",
	fisica: "física",
	fisico: "físico",
	gas: "gás",
	lavanderia: "lavanderia",
	manutencao: "manutenção",
	pedagio: "pedágio",
	publico: "público",
	salario: "salário",
	saude: "saúde",
	servicos: "serviços",
	transferencias: "transferências",
	vestuario: "vestuário",
};

export const NO_CATEGORY = "—";

/** "alimentacao" → "Alimentação", "dia-a-dia" → "Dia a dia". */
export const categoryName = (slug: string): string => {
	if (slug === "" || slug === NO_CATEGORY) return "Sem categoria";
	const words = slug
		.split(/[-:]/)
		.map((w) => ACCENTED[w] ?? w)
		.join(" ");
	return words.charAt(0).toUpperCase() + words.slice(1);
};
