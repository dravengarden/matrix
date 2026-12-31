import { Box } from "@mui/material";
import { useEffect, useState } from "react";
import { LoadingMark } from "./ui";

function advice(step: string): string {
  if (step.includes("sign-in")) return "Check sign-in in Settings.";
  if (step.includes("slot") || step.includes("limit"))
    return "Check other sessions on this account.";
  return "Check the Machine connection.";
}

/** Time observed on this page. The service does not timestamp individual steps. */
export function SessionWait({ step, title }: { step: string; title: string }) {
  const [elapsed, setElapsed] = useState(0);
  const [hidden, setHidden] = useState(false);
  useEffect(() => {
    const began = Date.now();
    let timer: number | undefined;
    function update() {
      window.clearTimeout(timer);
      setHidden(document.hidden);
      if (document.hidden) return;
      const ms = Math.max(0, Date.now() - began);
      setElapsed(ms);
      const interval = ms < 60_000 ? 10_000 : 60_000;
      timer = window.setTimeout(update, ms < 300 ? 300 - ms : interval - (ms % interval));
    }
    update();
    document.addEventListener("visibilitychange", update);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", update);
    };
  }, []);
  const slow = elapsed >= 60_000;
  return (
    <>
      <Box
        component="span"
        sx={{
          display: "flex",
          visibility: elapsed < 300 ? "hidden" : "visible",
          animationPlayState: hidden || elapsed < 300 ? "paused" : "running",
        }}
      >
        <LoadingMark decorative />
      </Box>
      <Box
        component="span"
        sx={{ typography: "caption", color: "text.secondary", overflowWrap: "anywhere" }}
      >
        <Box component="span" sx={{ color: "text.primary", fontWeight: 650 }}>
          {title}
        </Box>
        {" · "}
        {step}
        {elapsed >= 10_000 && (
          <span aria-hidden="true" style={{ fontVariantNumeric: "tabular-nums" }}>
            {" · "}
            {slow ? Math.floor(elapsed / 60_000) + " min" : Math.floor(elapsed / 1000) + "s"}
          </span>
        )}
        {slow && " · Taking longer than usual. " + advice(step)}
      </Box>
    </>
  );
}
