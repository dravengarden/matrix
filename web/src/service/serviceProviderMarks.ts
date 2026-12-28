import { display as antigravity } from "../../../plugins/antigravity/provider.json";
import { display as piOpenai } from "../../../plugins/matrix-pi-openai/provider.json";
import { display as piAnthropic } from "../../../plugins/matrix-pi-anthropic/provider.json";
import { display as codex } from "../../../plugins/codex/provider.json";
import { display as codexDeepSeek } from "../../../plugins/codex-deepseek/provider.json";
import { display as harness } from "../../../plugins/deepseek-harness/provider.json";
import { display as grok } from "../../../plugins/grok/provider.json";
import type { cachedProviderPresentationEntry } from "../providerCatalog";
import { newServiceOnly } from "./serviceFunctions";

type Entry = NonNullable<ReturnType<typeof cachedProviderPresentationEntry>>;
type UiAsset = Entry["manifest"]["ui"]["assets"][number];
interface Display {
  readonly name: string;
  readonly mark_view_box: string;
  readonly mark_path: string;
  readonly mark_gradient?: Extract<UiAsset["content"], { kind: "vector_path" }>["gradient"];
}
function mark({ name, mark_view_box, mark_path, mark_gradient }: Display): UiAsset {
  return {
    id: "mark",
    role: "icon",
    media_type: "image/svg+xml",
    digest: "",
    accessible_label: name,
    content: {
      kind: "vector_path",
      view_box: mark_view_box,
      path: mark_path,
      ...(mark_gradient ? { gradient: mark_gradient } : {}),
    },
  };
}
const MARKS: ReadonlyMap<string, UiAsset> = new Map([
  ["codex", mark(codex)],
  ["grok", mark(grok)],
  ["codex-deepseek", mark(codexDeepSeek)],
  ["deepseek-harness", mark(harness)],
  ["matrix-pi-openai", mark(piOpenai)],
  ["matrix-pi-anthropic", mark(piAnthropic)],
  ["antigravity", mark(antigravity)],
]);

/** The new Matrix has no Provider catalog. Its page brings the marks of the
 * providers it can start. */
export function bundledMark(provider: string): UiAsset | undefined {
  return newServiceOnly() ? MARKS.get(provider) : undefined;
}
