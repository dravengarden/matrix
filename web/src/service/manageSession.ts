/** A change of a whole session on the new Matrix. The adapter reads the session
 * again before it answers, so the page shows what the service stored. */
export type SessionChange = { readonly kind: "rename"; readonly title: string };
type Manage = (
  session: string,
  change: SessionChange,
) => Promise<{ readonly state: "done" | "refused" | "unclear"; readonly reason?: string }>;

export async function manageSession(session: string, change: SessionChange): Promise<void> {
  const manage = (globalThis as { matrixManage?: Manage }).matrixManage;
  const result = await manage?.(session, change);
  if (result?.state !== "done")
    throw new Error(result?.reason ?? "The new Matrix cannot be reached. Nothing was changed.");
}
