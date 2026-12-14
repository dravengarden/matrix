import { useEffect, useState } from "react";
import {
  fetchDelegatedReviews,
  fetchReviewRecognizers,
  fetchSessionPinnedDocs,
  PinnedDocRequestError,
  type AdvertisedRecognizersResponse,
} from "../api/pinnedDocsApi";
import { pinDocument, rememberPinnedDoc } from "./library";
import { activeSessionDocs, matchingResourcePin } from "./model";

const cache = new Map<string, { value: AdvertisedRecognizersResponse; readAt: number }>();
const inflight = new Map<string, Promise<AdvertisedRecognizersResponse>>();

function loadRecognizers(id: string) {
  const cached = cache.get(id);
  if (cached && Date.now() - cached.readAt < 30_000) return Promise.resolve(cached.value);
  const pending = inflight.get(id);
  if (pending) return pending;
  const request = fetchReviewRecognizers(id)
    .then((res) => {
      cache.set(id, { value: res, readAt: Date.now() });
      return res;
    })
    .finally(() => inflight.delete(id));
  inflight.set(id, request);
  return request;
}

export function useReviewRecognizers(
  sessionId: string | null,
): AdvertisedRecognizersResponse | null {
  const [loaded, setLoaded] = useState<{ id: string; value: AdvertisedRecognizersResponse }>();
  useEffect(() => {
    if (!sessionId) return;
    let active = true;
    void loadRecognizers(sessionId)
      .then((value) => {
        if (active) setLoaded({ id: sessionId, value });
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [sessionId]);
  return sessionId
    ? loaded?.id === sessionId
      ? loaded.value
      : (cache.get(sessionId)?.value ?? null)
    : null;
}

async function findDelegatedResourcePin(sessionId: string, uri: string) {
  const response = await fetchDelegatedReviews(sessionId).catch(() => null);
  if (!response) return undefined;
  const docs = activeSessionDocs({
    docs: response.children.flatMap((child) => child.docs),
    active_spec_id: null,
  });
  const exact = docs.filter((doc) => doc.resource_uri === uri || doc.workspace_path === uri);
  if (exact.length === 1) return exact[0];
  if (exact.length > 1) return undefined;
  return matchingResourcePin({ docs, active_spec_id: null }, uri);
}

const pendingPins = new Map<string, Promise<string>>();

export function openResourcePinId(sessionId: string, uri: string): Promise<string> {
  const key = JSON.stringify([sessionId, uri]);
  const pending = pendingPins.get(key);
  if (pending) return pending;
  const request = fetchSessionPinnedDocs(sessionId)
    .then(async (pins) => {
      const existing = matchingResourcePin(pins, uri);
      if (existing) return existing.id;
      try {
        return (await pinDocument(sessionId, { source: { kind: "resource", uri } })).doc.id;
      } catch (error) {
        if (error instanceof PinnedDocRequestError && error.status === 404) {
          const delegated = await findDelegatedResourcePin(sessionId, uri);
          if (delegated) {
            rememberPinnedDoc(delegated);
            return delegated.id;
          }
          if (!uri.includes("://")) {
            throw new PinnedDocRequestError(
              `${uri} was not found in this session's worktree.`,
              404,
            );
          }
        }
        throw error;
      }
    })
    .finally(() => pendingPins.delete(key));
  pendingPins.set(key, request);
  return request;
}
