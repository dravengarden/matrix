import { Component, createContext, Fragment, memo, type RefObject } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import rehypeKatex from "rehype-katex";
import { markdownRemarkPlugins } from "../markdownPlugins";

// Remark offsets are relative to the input of this particular parser.
export const MarkdownSource = createContext<{ current: string } | null>(null);

interface Options {
  components: Components;
  frontmatter: boolean;
  previewLinks: boolean;
  streaming: boolean;
  text: string;
}

const Block = memo(function Block({ components, frontmatter, previewLinks, streaming, text }: Options) {
  return (
    <MarkdownSource.Provider value={streaming ? { current: text } : null}>
      <ReactMarkdown
        remarkPlugins={markdownRemarkPlugins(frontmatter, previewLinks)}
        rehypePlugins={[rehypeKatex]}
        components={components}
      >
        {text}
      </ReactMarkdown>
    </MarkdownSource.Provider>
  );
});

// Only cut after a blank line at top level. A definition anywhere can change
// earlier links. Reject potential definitions (including multiline labels),
// containers, HTML, display math, indented code and tables outside fences.
function stableEnd(source: string): number | null {
  let fence = "";
  let end = 0;
  let start = 0;
  while (start < source.length) {
    const newline = source.indexOf("\n", start);
    const line = source.slice(start, newline < 0 ? source.length : newline);
    if (fence) {
      const close = /^ {0,3}(`{3,}|~{3,})[ \t]*$/u.exec(line)?.[1];
      if (close?.startsWith(fence)) fence = "";
    } else {
      const open = /^ {0,3}(`{3,}|~{3,})(.*)$/u.exec(line);
      if (open) {
        fence = open[1]!;
        if (fence.startsWith("`") && open[2]!.includes("`")) return null;
      } else if (/^(?: {4}| *\t| {0,3}(?:>|\[|\$\$|(?:[*+-]|\d+[.)])(?:\s|$)))|[<|\r]/u.test(line)) {
        return null;
      } else if (newline >= 0 && line === "") {
        end = newline + 1;
      }
    }
    if (newline < 0) break;
    start = newline + 1;
  }
  return end;
}

interface Plan {
  prefix: string[];
  tail: string;
}

function whole(text: string): Plan {
  return { prefix: [], tail: text };
}

// Batch all paragraphs completed in the same update into one parser. Keep the
// last batch mutable until its separator arrives. Rewrites invalidate the plan.
export function planBlocks(text: string, previous: Plan = whole("")): Plan {
  let offset = 0;
  for (const batch of previous.prefix) {
    if (!text.startsWith(batch, offset)) return planBlocks(text);
    offset += batch.length;
  }
  const suffix = text.slice(offset);
  const end = stableEnd(suffix);
  if (end === null) return whole(text);
  if (!end || !suffix.slice(0, end).trim()) return { prefix: previous.prefix, tail: suffix };
  return {
    prefix: [...previous.prefix, suffix.slice(0, end)],
    tail: suffix.slice(end),
  };
}

interface Props extends Options {
  root: RefObject<HTMLDivElement | null>;
}

const SCROLLERS = "pre, [data-markdown-table-scroll], .katex-display";

// The canonical pass (or a late definition) can replace slice-local scrollers.
// Snapshot only on that transition, never read layout on individual deltas.
export class MarkdownBlocks extends Component<Props, Plan, number[] | null> {
  override state = whole("");

  static getDerivedStateFromProps(props: Props, previous: Plan): Plan {
    return props.streaming && !props.frontmatter ? planBlocks(props.text, previous) : whole(props.text);
  }

  override getSnapshotBeforeUpdate(_: Props, previous: Plan): number[] | null {
    const wasSplit = previous.prefix.length > 1 || (previous.prefix.length === 1 && previous.tail !== "");
    if (!wasSplit || this.state.prefix.length) return null;
    const elements = this.props.root.current?.querySelectorAll(SCROLLERS);
    return elements ? Array.from(elements, (el) => el.scrollLeft) : null;
  }

  override componentDidUpdate(_: Props, _state: Plan, offsets: number[] | null): void {
    if (!offsets?.some(Boolean)) return;
    this.props.root.current?.querySelectorAll(SCROLLERS).forEach((el, i) => {
      if (offsets[i]) el.scrollLeft = offsets[i];
    });
  }

  override render() {
    const { prefix, tail } = this.state;
    const { components, frontmatter, previewLinks, streaming } = this.props;
    const parts = tail || !prefix.length ? [...prefix, tail] : prefix;
    return parts.map((text, index) => (
      <Fragment key={index}>
        {index > 0 && "\n"}
        <Block
          components={components}
          frontmatter={frontmatter}
          previewLinks={previewLinks}
          streaming={streaming}
          text={text}
        />
      </Fragment>
    ));
  }
}
