import { BrokenImageOutlined } from "@mui/icons-material";
import { Box } from "@mui/material";
import { useState } from "react";
import { ProtectedImage } from "../ProtectedImage";
import { UI_FONT_FAMILY } from "../ui/tokens/designTokens";
import { MARKDOWN_CODE_FONT_SIZE } from "./markdownStyles";

const IMAGE_RE = /!\[([^\]]*)\]\(\s*(<[^>]+>|[^()\s]+)\s*(?:"[^"]*")?\)/g;
export function parseImages(md: string): { src: string; alt: string }[] {
  const out: { src: string; alt: string }[] = [];
  for (const m of md.matchAll(IMAGE_RE)) {
    const alt = m[1] ?? "";
    // `<url>` angle-bracket form strips the brackets.
    const raw = m[2] ?? "";
    const src = raw.startsWith("<") && raw.endsWith(">") ? raw.slice(1, -1) : raw;
    if (src && !src.startsWith("matrix-att:") && !src.startsWith("cowboy-att:")) out.push({ src, alt });
  }
  return out;
}

/** A Markdown image whose address does not load, such as a placeholder
 *  (`<gif link>`) or a path on the agent's machine, keeps its alt text and
 *  address readable instead of the browser's broken-image glyph. */
function UnavailableMarkdownImage({ src: encoded, alt }: { src: string; alt: string }): React.JSX.Element {
  // react-markdown percent-encodes the destination; show what the agent wrote.
  let src = encoded;
  try {
    src = decodeURI(encoded);
  } catch {
    // Keep a malformed escape as written.
  }
  const label = alt.trim() || src.split(/[/?#]/).filter(Boolean).at(-1) || src;
  return (
    <Box
      component="span"
      role="img"
      aria-label={`Image unavailable: ${label}`}
      title={src}
      data-markdown-image-unavailable
      sx={{
        display: "inline-flex",
        alignItems: "center",
        gap: 0.75,
        maxWidth: "100%",
        my: 0.5,
        px: 1,
        py: 0.5,
        fontSize: MARKDOWN_CODE_FONT_SIZE,
        fontStyle: "normal",
        color: "text.secondary",
        bgcolor: "action.hover",
        border: 1,
        borderColor: "divider",
        borderRadius: 1,
        overflowWrap: "anywhere",
        verticalAlign: "middle",
      }}
    >
      <BrokenImageOutlined sx={{ fontSize: "1.2em", flexShrink: 0 }} />
      <span>
        {label}
        {label !== src && (
          <Box component="span" sx={{ opacity: 0.7, fontFamily: UI_FONT_FAMILY.mono }}>
            {" · "}
            {src}
          </Box>
        )}
      </span>
    </Box>
  );
}

export function MarkdownImage(
  { src, alt, onOpen, onFail }: {
    src: string;
    alt: string;
    onOpen: (src: string) => void;
    onFail: (src: string) => void;
  },
): React.JSX.Element {
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  if (failedSrc === src) return <UnavailableMarkdownImage src={src} alt={alt} />;
  return (
    <Box
      component={ProtectedImage}
      src={src}
      alt={alt}
      loading="lazy"
      onClick={() => onOpen(src)}
      onError={() => {
        setFailedSrc(src);
        onFail(src);
      }}
      sx={{
        display: "block",
        maxWidth: "100%",
        maxHeight: 200,
        width: "auto",
        my: 0.5,
        borderRadius: 1,
        border: 1,
        borderColor: "divider",
        objectFit: "contain",
        cursor: "zoom-in",
      }}
    />
  );
}

