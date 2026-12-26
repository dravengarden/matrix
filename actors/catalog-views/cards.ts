import { digest } from "./digest.ts";
import {
	decodeCardInput,
	decodeAnswer,
	Refusal,
	type T_Answer,
	type T_CardInput,
	type T_Cards,
	type T_Fields,
	type T_Kind,
	type T_Profiles,
} from "./contract.generated.ts";
import { canonical, object, parse, sensitive } from "./json.ts";

// Display facts only. Rust has already scoped each row, name and link.
const vocabulary: Readonly<Record<T_Kind, readonly (keyof T_Fields)[]>> = {
	agent: ["runtime", "backend", "usable", "revision"],
	route: ["candidates"],
	account: ["provider", "provider_key", "eligible", "ready"],
	identity: ["verified"],
	entitlement: ["eligible"],
	machine: ["connected", "schedulable", "sessions"],
	service: ["active"],
	session: ["runtime", "status", "queued"],
	call: ["runtime", "status"],
	runtime: ["available"],
	model: ["family", "vendor", "maker", "revision"],
	skill: ["revision", "bindings"],
	mcp_server: ["revision", "bindings"],
	policy_profile: ["revision", "bindings", "shared"],
	automation: [
		"active_revision",
		"pending_revision",
		"approval_pending",
		"status",
	],
	workspace: ["available"],
	provider: ["provider_key", "revision"],
	offering: ["revision", "task", "context_window"],
};

function safe(s: string): boolean {
	return !sensitive(s) && !/[/\\\p{Cc}]|authorization/iu.test(s);
}
function short(value: unknown): string {
	return digest(canonical(value)).slice(0, 16);
}
function supplyLinks(links: readonly string[]) {
	const counts = new Map<string, number>();
	return links.filter((link) => {
		const index = link.indexOf(":");
		if (index < 1) return false;
		const kind = link.slice(0, index);
		const count = (counts.get(kind) ?? 0) + 1;
		counts.set(kind, count);
		return count <= 8;
	});
}

function display(kind: T_Kind, name: string): string {
	if (kind === "offering") {
		if (name === "@cf/deepseek-ai/deepseek-r1-distill-qwen-32b")
			return "DeepSeek R1 Distill Qwen 32B";
		return safe(name) ? name : "Model offering";
	}
	return safe(name) ? name : "[redacted]";
}

function card(row: T_CardInput) {
	const { kind, id, agent } = row;
	const allowed = vocabulary[kind];
	const facts = Object.fromEntries(
		allowed.flatMap((key) => {
			const value = row.facts[key];
			return value === undefined || (typeof value === "string" && !safe(value))
				? []
				: [[key, value] as const];
		}),
	);
	const name = display(kind, row.name);
	const ref = kind + ":" + id;
	const supply = ["model", "offering", "provider"].includes(kind);

	let rev = short([
		ref,
		name,
		facts["revision"],
		facts["runtime"],
		facts["backend"],
		facts["vendor"],
		facts["family"],
	]);
	const api_rev = "matrix.card.v1";
	let state: string = row.state;
	let summary = kind + " " + state;
	if (agent !== undefined) {
		if (
			kind !== "agent" ||
			!/^[a-f0-9]{16}$/.test(agent.definition_rev) ||
			row.facts.usable === undefined
		)
			return new Refusal();
		rev = agent.definition_rev;
		state = agent.archived ? "archived" : row.facts.usable ? "ok" : "blocked";
		summary = "agent " + state;
		if (row.facts.usable && agent.activation !== undefined)
			summary =
				agent.activation === "override"
					? "agent runtime override"
					: "agent pending activation";
	} else if (kind === "route") {
		if (
			row.links.length > 16 ||
			row.links.length !== row.facts.candidates ||
			row.links.some((link) => !link.startsWith("agent:"))
		)
			return new Refusal();
		rev = short(row.links.map((link) => link.slice(6)));
	} else if (kind === "automation") {
		rev = short([id, facts["active_revision"], facts["pending_revision"]]);
	}
	if (kind === "machine" || kind === "service") {
		if (
			row.definition_rev === undefined ||
			!/^[a-f0-9]{16}$/.test(row.definition_rev)
		)
			return new Refusal();
		rev = row.definition_rev;
	} else if (row.definition_rev !== undefined) return new Refusal();
	// A hidden member still contributes to the route count and definition.
	const links = (supply ? supplyLinks(row.links) : row.links).filter(safe);
	if (
		row.observation !== undefined &&
		(!["skill", "mcp_server", "policy_profile"].includes(kind) ||
			row.facts.bindings === undefined ||
			!/^[a-f0-9]{64}$/.test(row.observation))
	)
		return new Refusal();
	const facet = row.supply === undefined ? undefined : parse(row.supply);
	if (
		facet !== undefined &&
		(!supply || !object(facet) || facet instanceof Refusal)
	)
		return new Refusal();
	const facets =
		row.observation !== undefined && row.facts.bindings !== undefined
			? {
					bindings: {
						rev: row.observation,
						tokens: Math.min(row.facts.bindings, 32) * 24,
					},
				}
			: facet === undefined
				? {}
				: {
						supply: {
							rev: short(facet),
							tokens: Math.ceil(
								new TextEncoder().encode(canonical(facet)).length / 3,
							),
						},
					};
	return {
		ref,
		kind,
		name,
		state,
		summary,
		rev,
		api_rev,
		facts,
		links,
		view_rev: row.observation ?? short([api_rev, ref, links]),
		live_rev: short([state, facts]),
		actions: [],
		facets,
	};
}

// Rust BTreeMap<String, _> orders UTF-8 by scalar value, including beyond the BMP.
function byRef(a: string, b: string): number {
	for (let i = 0; i < Math.min(a.length, b.length); i++) {
		const left = a.codePointAt(i),
			right = b.codePointAt(i);
		if (left !== undefined && right !== undefined && left !== right)
			return left - right;
	}
	return a.length - b.length;
}

export function project(input: T_Cards): T_Answer | Refusal {
	const cards = new Map<string, ReturnType<typeof card>>();
	const runtimes = new Map<string, boolean>();
	for (const row of input.rows) {
		if (input.runtimes === true && row.kind === "agent") {
			const runtime = row.facts.runtime;
			if ((runtime === undefined || runtime.length === 0) && safe(row.id))
				return new Refusal();
			if (runtime !== undefined && safe(runtime) && runtime.length > 0)
				runtimes.set(
					runtime,
					runtimes.get(runtime) === true || row.facts.usable === true,
				);
		}
		if (!safe(row.kind + ":" + row.id)) continue;
		if (row.id.length === 0 || !safe(row.state)) return new Refusal();
		const item = card(row);
		if (item instanceof Refusal) return item;
		cards.set(item.ref, item);
	}
	for (const [id, available] of runtimes) {
		const row = decodeCardInput({
			kind: "runtime",
			id,
			name: id,
			state: available ? "ok" : "blocked",
			facts: { available },
			links: [],
		});
		if (row instanceof Refusal) return row;
		cards.set("runtime:" + id, card(row));
	}
	return decodeAnswer({
		tag: "cards",
		cards: [...cards.keys()].sort(byRef).map((key) => cards.get(key)),
	});
}

function agents(first: string) {
	return [first];
}

// The Rust reader checks the resource payload, digest and owner. Each opaque
// resource reference refers only to its checked row in the current snapshot.
export function group(input: T_Profiles): T_Answer | Refusal {
	const cards = [];
	const seen = new Set<string>();
	let prior:
		| {
				readonly id: string;
				readonly revision: number;
				readonly resource: string;
				readonly shared: boolean;
				readonly affected_agents: ReturnType<typeof agents>;
		  }
		| undefined;
	for (const row of input.rows) {
		const { id, revision, resource, agent_id, shared } = row;
		if (
			id.length === 0 ||
			revision === 0 ||
			resource.length === 0 ||
			agent_id.length === 0
		)
			return new Refusal();

		if (prior !== undefined && prior.id === id && prior.revision === revision) {
			if (prior.resource !== resource || prior.shared !== shared)
				return new Refusal();
			prior.affected_agents.push(agent_id);
		} else {
			const key = canonical([id, revision]);
			if (seen.has(key)) return new Refusal();
			seen.add(key);
			prior = {
				id,
				revision,
				resource,
				affected_agents: agents(agent_id),
				shared,
			};
			cards.push(prior);
		}
	}
	return decodeAnswer({ tag: "profiles", cards });
}
