import { decodeAnswer, type T_Answer, type T_Command, Refusal } from "./contract.generated";
import { digest } from "./digest";
import { overview } from "./aggregate";
import { latency, locks } from "./query";
import { catalog, spans, targets } from "./performance";
import { anomalies, incidents, journal, rollups, page } from "./ui";

export function view(command: T_Command): T_Answer | Refusal {
  const [facts] = command.facts;
  if (facts === undefined)
    return decodeAnswer({
      tag: "digest",
      value: {
        schema: "matrix.signal-digest/v1",
        status: "no_digest",
        coverage_complete: false,
        findings: [],
      },
    });
  if (command.facts.length !== 1) return new Refusal();
  const answer = (value: unknown) => decodeAnswer({ tag: facts.tag, value });
  switch (facts.tag) {
    case "anomaly_page":
      return answer(page(facts));
    case "targets":
      return answer(targets(facts));
    case "locks":
      return answer(locks(facts));
    case "latency":
      return answer(latency(facts));
    case "catalog":
      return answer(catalog(facts));
    case "digest":
      return answer(digest(facts));
    case "overview":
      return answer(overview(facts));
    case "spans":
      return answer(spans(facts));
    case "ui":
      return answer(rollups(facts));
    case "incidents":
      return answer(incidents(facts));
    case "journal":
      return answer(journal(facts));
    case "find":
      return answer(anomalies(facts));
  }
}
