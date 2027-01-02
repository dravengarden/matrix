import { array, record } from "../crates/service/contract.generated.ts";

/** The side questions and answers of a page as the text of one draft, in the
 *  words of the old server, or why there is none. */
export function sideDraft(body: unknown): { readonly text: string } | { readonly reason: string } {
  const exchanges = record(body) ? body["exchanges"] : undefined;
  if (!array(exchanges) || exchanges.length === 0 || exchanges.length > 64)
    return { reason: "Provide between 1 and 64 side exchanges" };
  let text = "Side conversation\n";
  for (const one of exchanges) {
    const question = record(one) ? one["question"] : undefined, answer = record(one) ? one["answer"] : undefined;
    if (typeof question !== "string" || question.trim() === "" || typeof answer !== "string" || answer.trim() === "")
      return { reason: "Each exchange needs a question and answer" };
    text += `\nQuestion: ${question}\n\nAnswer: ${answer}\n`;
  }
  return { text };
}
