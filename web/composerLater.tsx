// The message field of a phone (composerPart.ts), and its place until it is here.
import type { ComponentProps, JSX } from "react";
import { useEffect } from "react";
import { Box } from "@mui/material";
import { askForComposer, composer } from "./composerPart";
import { mobileComposerKeyboardGap, mobileComposerStackGap } from "./src/mobileComposerPrimitives";
import { useNavbarAtBottom } from "./src/navbarSettings";
import { useReadingSettings } from "./src/readingSettings";

type Composer = typeof import("./src/mobile/MobileComposer").MobileComposer;

export function MobileComposer(props: ComponentProps<Composer>): JSX.Element {
  const here = composer.use();
  const navbarAtBottom = useNavbarAtBottom();
  const { padding } = useReadingSettings();
  useEffect(() => { void askForComposer(); }, []);
  if (here) return <here.MobileComposer {...props} />;
  return (
    <Box
      data-composer-loading
      sx={{
        pt: `${String(mobileComposerStackGap)}px`,
        pb: navbarAtBottom ? `${String(mobileComposerKeyboardGap)}px` : "max(env(safe-area-inset-bottom), 10px)",
        pl: `max(env(safe-area-inset-left), ${String(padding)}px)`,
        pr: `max(env(safe-area-inset-right), ${String(padding)}px)`,
      }}
    >
      <Box role="status" sx={{ boxSizing: "border-box", height: 99, p: 1.5, border: 1, borderColor: "divider", borderRadius: "14px", color: "text.secondary", fontSize: "1rem" }}>
        Loading the message field…
      </Box>
    </Box>
  );
}
