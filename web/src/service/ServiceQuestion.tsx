import { Typography } from "@mui/material";
import { useEffect, useState } from "react";
import { ConfirmSheet } from "../Sheet";

interface Question {
  readonly title: string;
  readonly text: string;
  readonly confirm: string;
  readonly cancel: string;
  readonly signal: AbortSignal;
}

/** A question of the client adapter, asked in the page's own dialog. */
export function ServiceQuestion(): React.JSX.Element {
  const [asked, ask] = useState<Question & { readonly answer: (yes: boolean) => void }>();
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const host = globalThis as { matrixAsk?: (question: Question) => Promise<boolean> };
    host.matrixAsk = (question) =>
      new Promise((resolve) => {
        const answer = (yes: boolean): void => {
          setOpen(false);
          resolve(yes);
        };
        question.signal.addEventListener("abort", () => answer(false), { once: true });
        ask({ ...question, answer });
        setOpen(true);
      });
    return () => {
      delete host.matrixAsk;
    };
  }, []);
  return (
    <ConfirmSheet
      open={open}
      onClose={() => asked?.answer(false)}
      title={asked?.title ?? ""}
      confirm={{
        label: asked?.confirm ?? "",
        cancelLabel: asked?.cancel ?? "",
        onConfirm: () => asked?.answer(true),
      }}
    >
      <Typography variant="body2" color="text.secondary">
        {asked?.text}
      </Typography>
    </ConfirmSheet>
  );
}
