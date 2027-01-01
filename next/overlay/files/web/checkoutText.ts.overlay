// The session list and its existing confirmation sheets own presentation.
// Only the page with a checkout report has different copy.
import { useSyncExternalStore } from "react";

type Report = {
  confirmation(text: string): string;
  subscribe(listener: () => void): () => void;
  read(): string;
};

const report = (globalThis as typeof globalThis & { matrixCheckoutReport?: Report }).matrixCheckoutReport;
const idle = () => () => {};
const empty = () => "";

export const checkoutCopy = (text: string): string => report?.confirmation(text) ?? text;
export const useCheckoutStatus = (open: boolean): string =>
  useSyncExternalStore(open && report ? report.subscribe : idle, open && report ? report.read : empty);
