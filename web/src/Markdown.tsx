// Lazy wrapper around `./MarkdownImpl`. Splits the markdown parser +
// syntax-highlighter into their own chunks (see vite.config.ts), so the
// initial page load stays small on mobile. The fallback shows the
// raw markdown text in the reading font, so the conversation can be read
// while the chunks are on their way.

import { Component, type ErrorInfo, memo, type ReactNode } from "react";
import { Box } from "@mui/material";
import { readingParts } from "./readingParts";
import { whenReady } from "./whenReady";

type Renderer = typeof import("./MarkdownImpl").default;
const MarkdownImpl = whenReady<React.ComponentProps<Renderer>>(
  async () => {
    await readingParts();
    return (await import("./MarkdownImpl")).default;
  },
  ({ text }) => <MarkdownSourceFallback text={text} />,
);
// Evaluate the warmed files alongside the history read. The boundary
// reports import errors when the first reader mounts.
if (typeof window !== "undefined") void MarkdownImpl.start().catch(() => {});

class MarkdownBoundary extends Component<
  { children: ReactNode; text: string },
  { failed: boolean }
> {
  override state = { failed: false };

  static getDerivedStateFromError(): { failed: boolean } {
    return { failed: true };
  }

  override componentDidCatch(error: Error, info: ErrorInfo): void {
    console.warn("Markdown rendering fell back to source", error, info.componentStack);
  }

  override componentDidUpdate(previous: Readonly<{ children: ReactNode; text: string }>): void {
    if (this.state.failed && previous.text !== this.props.text) this.setState({ failed: false });
  }

  override render(): ReactNode {
    if (!this.state.failed) return this.props.children;
    return <MarkdownSourceFallback text={this.props.text} />;
  }
}

function MarkdownSourceFallback({ text }: { text: string }): React.JSX.Element {
  return (
    <Box
      data-markdown-fallback
      sx={{
        whiteSpace: "pre-wrap",
        overflowWrap: "anywhere",
      }}
    >
      {text}
    </Box>
  );
}

export const Markdown = memo(function Markdown({
  text,
  invert = false,
  centerCopy = false,
  touchWrap = false,
  streaming = false,
  previewLinks = false,
  frontmatter = false,
  onLinkClick,
}: {
  text: string;
  invert?: boolean;
  /** The text is still being produced; an unclosed code fence is not final. */
  streaming?: boolean;
  /** Present an unfinished link as its label while the shown reply can grow. */
  previewLinks?: boolean;
  /** Vertically center the copy control in compact single-line code cards. */
  centerCopy?: boolean;
  /** Soft-wrap fenced code on touch surfaces. */
  touchWrap?: boolean;
  /** The text is a Markdown file: hide its leading YAML front matter. Off for
   *  chat prose, where a reply wrapped in `---` rules is content. */
  frontmatter?: boolean;
  /** Claim a link before it opens as a web address — the code reviewer uses
   *  this to follow a relative path to another file in the workspace. Return
   *  true when the host navigated. */
  onLinkClick?: (href: string, event: React.MouseEvent) => boolean;
}): React.JSX.Element {
  return (
    <MarkdownBoundary text={text}>
      <MarkdownImpl
        text={text}
        invert={invert}
        centerCopy={centerCopy}
        touchWrap={touchWrap}
        streaming={streaming}
        previewLinks={previewLinks}
        frontmatter={frontmatter}
        {...(onLinkClick ? { onLinkClick } : {})}
      />
    </MarkdownBoundary>
  );
});
