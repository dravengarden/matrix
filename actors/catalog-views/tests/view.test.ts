import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import worker from "../worker.ts";
import { canonical, parse } from "../json.ts";
import {
	Refusal,
	decodeCommand,
	type T_Answer,
} from "../contract.generated.ts";
import { view } from "../rules.ts";

async function answer(input: unknown): Promise<T_Answer | Refusal> {
	const command = decodeCommand({ nowMs: 1, facts: [input] });
	return command instanceof Refusal ? command : view(command);
}

test("strict JSON rejects duplicate names, invalid text and non-integer spellings", () => {
	for (const text of [
		'{"a":1,"\\u0061":2}',
		'["\\ud800"]',
		"1.0",
		"-0",
		"1e3",
		"9007199254740992",
		"{}true",
		'{"a":"e\\u0301"}',
	]) {
		assertEquals(parse(text) instanceof Refusal, true);
	}
	assertEquals(
		canonical(parse('{"2":1,"10":3,"a":{"a":"é"}}')),
		'{"10":3,"2":1,"a":{"a":"é"}}',
	);
});

test("closed read-only worker rejects unknown commands and malformed transport", async () => {
	for (const body of [
		"{}",
		'{"facts":[],"nowMs":1}',
		'{"facts":[{"tag":"cards","rows":[]}],"nowMs":1.2}',
		'{"nowMs":1,"nowMs":2,"facts":[{"tag":"cards","rows":[]}]}',
	]) {
		const response = await worker.fetch(
			new Request("https://pack.invalid/view", { method: "POST", body }),
		);
		assertEquals(response.status, 422);
		assertEquals(await response.text(), "");
	}
	const response = await worker.fetch(
		new Request("https://pack.invalid/view", {
			method: "POST",
			body: "x".repeat(1048577),
		}),
	);
	assertEquals(response.status, 413);
});

test("profile grouping preserves affected agents and exact revisions", async () => {
	const row = {
		id: "profile",
		revision: 2,
		agent_id: "a",
		resource: "checked-2",
		shared: true,
	};
	const rows = [
		row,
		{ ...row, agent_id: "b" },
		{ ...row, revision: 1, resource: "checked-1" },
	];
	assertEquals(await answer({ tag: "profiles", rows }), {
		tag: "profiles",
		cards: [
			{
				id: "profile",
				revision: 2,
				resource: "checked-2",
				affected_agents: ["a", "b"],
				shared: true,
			},
			{
				id: "profile",
				revision: 1,
				resource: "checked-1",
				affected_agents: ["a"],
				shared: true,
			},
		],
	});
	assertEquals(
		(await answer({
			tag: "profiles",
			rows: [row, { ...row, resource: "different" }],
		})) instanceof Refusal,
		true,
	);
});

test("cards drop foreign facts and unsafe links and separate live and view revisions", async () => {
	const row = {
		kind: "agent",
		id: "a",
		name: "unsafe/name",
		state: "ok",
		facts: { runtime: "pi", revision: 2, usable: true, active: true },
		links: ["runtime:pi", "private/path"],
	};
	const a = await answer({ tag: "cards", rows: [row, { ...row, id: "b" }] });
	const b = await answer({
		tag: "cards",
		rows: [{ ...row, state: "blocked", links: [] }],
	});
	if (
		a instanceof Refusal ||
		a.tag !== "cards" ||
		b instanceof Refusal ||
		b.tag !== "cards"
	)
		throw new Error("cards refused");
	const first = a.cards[0],
		other = b.cards[0];
	if (first === undefined || other === undefined)
		throw new Error("missing card");
	assertEquals(first.name, "[redacted]");
	assertEquals(first.links, ["runtime:pi"]);
	assertEquals(first.facts, { runtime: "pi", revision: 2, usable: true });
	assertEquals(first.rev, other.rev);
	assertEquals(first.view_rev === other.view_rev, false);
	assertEquals(first.live_rev === other.live_rev, false);
	assertEquals(first.actions, []);
	assertEquals(await answer({ tag: "cards", rows: [row, row] }), {
		tag: "cards",
		cards: [first],
	});
});

test("authorized supply links are bounded per kind and facets expose only a summary", async () => {
	const links = ["account", "offering"].flatMap((k) =>
		Array.from({ length: 10 }, (_, i) => k + ":" + String(i)),
	);
	const supply = '{"provider_key":"local"}';
	const provider = {
		kind: "provider",
		id: "p",
		name: "local",
		state: "ok",
		facts: { revision: 3, provider_key: "local" },
		links,
		supply,
	};
	const row = {
		kind: "offering",
		id: "o",
		name: "@cf/deepseek-ai/deepseek-r1-distill-qwen-32b",
		state: "ok",
		facts: { revision: 1, task: "chat" },
		links: [],
	};
	const result = await answer({ tag: "cards", rows: [provider, row] });
	if (result instanceof Refusal || result.tag !== "cards")
		throw new Error("supply refused");
	assertEquals(result.cards[1]?.links.length, 16);
	assertEquals(result.cards[1]?.facets.supply?.tokens, 8);
	assertEquals(result.cards[0]?.name, "DeepSeek R1 Distill Qwen 32B");
});

test("agent activation, immutable revision and aggregate availability", async () => {
	const agent = {
		archived: false,
		definition_rev: "0123456789abcdef",
		activation: "override",
	};
	const base = {
		kind: "agent",
		id: "a",
		name: "A",
		state: "ok",
		links: [],
		facts: { runtime: "pi", usable: true },
		agent,
	};
	const result = await answer({
		tag: "cards",
		runtimes: true,
		rows: [base, { ...base, id: "b", facts: { runtime: "pi", usable: false } }],
	});
	if (result instanceof Refusal || result.tag !== "cards")
		throw new Error("agent refused");
	assertEquals(
		result.cards.map((c) => c.summary),
		["agent runtime override", "agent blocked", "runtime ok"],
	);
	assertEquals(result.cards[0]?.rev, agent.definition_rev);
	assertEquals(result.cards[2]?.facts, { available: true });
});

test("page-independent observations and route membership revisions", async () => {
	const observation = "1".repeat(64);
	const profile = {
		kind: "policy_profile",
		id: "pol",
		name: "profile",
		state: "ok",
		facts: { revision: 2, bindings: 2, shared: true },
		links: ["agent:a"],
		observation,
	};
	const route = {
		kind: "route",
		id: "r",
		name: "r",
		state: "ok",
		facts: { candidates: 2 },
		links: ["agent:a", "agent:b"],
	};
	const result = await answer({ tag: "cards", rows: [profile, route] });
	if (result instanceof Refusal || result.tag !== "cards")
		throw new Error("rows refused");
	assertEquals(result.cards[0]?.view_rev, observation);
	assertEquals(result.cards[1]?.rev, "0473ef2dc0d324ab");
	assertEquals(
		(await answer({
			tag: "cards",
			rows: [{ ...route, links: ["agent:a"] }],
		})) instanceof Refusal,
		true,
	);
});

test("host view returns the checked answer directly and isolates consecutive calls", async () => {
	for (const name of ["visible-a", "visible-b"]) {
		const input = {
			tag: "cards",
			rows: [
				{
					kind: "model",
					id: "m",
					name,
					state: "ok",
					facts: { maker: "maker", revision: 1 },
					links: [],
				},
			],
		};
		const response = await worker.fetch(
			new Request("https://pack.invalid/view", {
				method: "POST",
				body: JSON.stringify({ nowMs: 3, facts: [input] }),
			}),
		);
		assertEquals(response.status, 200);
		const raw: unknown = await response.json();
		assertEquals(raw, await answer(input));
		const result = await answer(input);
		if (result instanceof Refusal || result.tag !== "cards")
			throw new Error("model refused");
		assertEquals(result.cards[0]?.name, name);
	}
});

test("unknown and extra snapshots and invalid UTF-8 refuse", async () => {
	const fact = { tag: "cards", rows: [] };
	for (const body of [
		JSON.stringify({ nowMs: 1, facts: [fact, fact] }),
		JSON.stringify({ nowMs: 1, facts: [{ ...fact, write: true }] }),
		new Uint8Array([255]),
	]) {
		const response = await worker.fetch(
			new Request("https://pack.invalid/view", { method: "POST", body }),
		);
		assertEquals(response.status, 422);
	}
});

test("unsafe refs are omitted, repeated refs replace and route revisions include hidden members", async () => {
	const identity = {
		kind: "identity",
		id: "one",
		name: "one",
		state: "ok",
		facts: { verified: false },
		links: ["account:1"],
	};
	const route = {
		kind: "route",
		id: "r",
		name: "r",
		state: "ok",
		facts: { candidates: 2 },
		links: ["agent:desk-helper-one", "agent:visible"],
	};
	const result = await answer({
		tag: "cards",
		rows: [
			route,
			identity,
			{ ...route, id: "task-planner-x" },
			{ ...identity, links: ["account:2"] },
		],
	});
	if (result instanceof Refusal || result.tag !== "cards")
		throw new Error("snapshot refused");
	assertEquals(
		result.cards.map((c) => c.ref),
		["identity:one", "route:r"],
	);
	assertEquals(result.cards[0]?.links, ["account:2"]);
	assertEquals(result.cards[1]?.facts, { candidates: 2 });
	assertEquals(result.cards[1]?.links, ["agent:visible"]);
});

test("binding facets need a visible observation and use the full count with a 32-row cap", async () => {
	const observation = "a".repeat(64);
	for (const kind of ["skill", "policy_profile", "mcp_server"]) {
		const row = {
			kind,
			id: "s",
			name: "s",
			state: "ok",
			facts: { bindings: 41 },
			links: [],
		};
		const result = await answer({
			tag: "cards",
			rows: [row, { ...row, id: "t", observation }],
		});
		if (result instanceof Refusal || result.tag !== "cards")
			throw new Error("bindings refused");
		assertEquals(result.cards[0]?.facets, {});
		assertEquals(result.cards[1]?.facets, {
			bindings: { rev: observation, tokens: 768 },
		});
	}
});

test("machine and service definitions have independent revisions", async () => {
	for (const kind of ["machine", "service"]) {
		const row = { kind, id: "r", name: "r", state: "ok", facts: {}, links: [] };
		for (const definition_rev of ["a".repeat(16), "b".repeat(16)]) {
			const result = await answer({
				tag: "cards",
				rows: [{ ...row, definition_rev }],
			});
			if (result instanceof Refusal || result.tag !== "cards")
				throw new Error("definition refused");
			assertEquals(result.cards[0]?.rev, definition_rev);
		}
	}
});

test("runtime cards share the UTF-8 ref order with other kinds", async () => {
	const agent = {
		kind: "agent",
		id: "a",
		name: "A",
		state: "ok",
		facts: { runtime: "pi", usable: true },
		links: [],
	};
	const row = { kind: "session", name: "S", state: "ok", facts: {}, links: [] };
	const result = await answer({
		tag: "cards",
		runtimes: true,
		rows: [{ ...row, id: "𐀀" }, agent, { ...row, id: "\ue000" }],
	});
	if (result instanceof Refusal || result.tag !== "cards")
		throw new Error("cards refused");
	assertEquals(
		result.cards.map((c) => c.ref),
		["agent:a", "runtime:pi", "session:\ue000", "session:𐀀"],
	);
});
