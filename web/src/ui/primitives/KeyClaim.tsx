import { presentUiResponse } from "@cowboy/app-shell";
import {
  createContext,
  useContext,
  useId,
  useLayoutEffect,
  useMemo,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";

/**
 * Key claims (requirements L74): the innermost focused owner of a key wins.
 * While a focused element uses a key itself (a search field clears on `Esc`,
 * the Vim editor leaves Insert on `Esc`), every keycap for that key outside
 * it draws `inactive`, so the screen never shows two live `Esc`s.
 *
 * A `KeyClaim` registers its keys while `active` (normally: it has focus).
 * For each key the owner is the deepest active claim (ties: the latest);
 * keycaps inside the owner keep their state, keycaps elsewhere showing that
 * key go inactive. Pure presentation: the claimer still has to consume the
 * key event itself (stopPropagation) — the claim only keeps the screen honest
 * about which `Esc` will fire.
 *
 * Claims live in the nearest `KeyClaimRoot` (one per app shell; one per card
 * on a Storybook board, so cards never dim each other). Without a root they
 * share one page-wide store. The root also keeps the stack of open modal
 * layers (`ModalLayer`), so "topmost modal" is per root too.
 *
 * Modal layers rank before depth: only claims in the topmost open layer can
 * own a key. A covered modal's claims (its field's `Esc`) never outrank the
 * modal above it, even when that modal was opened from another component
 * tree as a sibling layer with a shallower claim chain.
 *
 * Claims and layers register in layout effects, so a newly opened modal and
 * the keycaps it silences change in the same frame (no live-key flash).
 */

export interface Claim {
  readonly id: string;
  readonly keys: readonly string[];
  /** Nesting depth of the claimer (number of enclosing claims). */
  readonly depth: number;
  /** A layer claim (a modal's own `Esc`/`↵`): claim hints never describe it. */
  readonly layer?: boolean | undefined;
  /** The innermost layer claim this claim sits in (itself for a layer); `null` outside any. */
  readonly layerId?: string | null | undefined;
  /**
   * Stacking order of the modal layer the claim sits in (`ModalLayer` mount
   * order; 0 outside any). Claims below the topmost layer own no key.
   */
  readonly layerOrder?: number | undefined;
}

class ClaimStore {
  private claims: readonly Claim[] = [];
  private layers: readonly number[] = [];
  private readonly listeners = new Set<() => void>();
  readonly subscribe = (l: () => void): (() => void) => {
    this.listeners.add(l);
    return () => this.listeners.delete(l);
  };
  readonly snapshot = (): readonly Claim[] => this.claims;
  add(claim: Claim): void {
    this.claims = [...this.claims, claim];
    this.emit();
  }
  remove(claim: Claim): void {
    this.claims = this.claims.filter((c) => c !== claim);
    this.emit();
  }
  /** Order of the topmost open modal layer; `undefined` when none is open. */
  readonly topLayer = (): number | undefined =>
    this.layers.length === 0 ? undefined : Math.max(...this.layers);
  addLayer(order: number): void {
    this.layers = [...this.layers, order];
    this.emit();
  }
  removeLayer(order: number): void {
    this.layers = this.layers.filter((o) => o !== order);
    this.emit();
  }
  private emit(): void {
    for (const l of this.listeners) l();
  }
}

const PAGE_STORE = new ClaimStore();
const ClaimStoreContext = createContext<ClaimStore>(PAGE_STORE);
const ClaimChainContext = createContext<readonly string[]>([]);
/** The innermost layer claim (modal or menu) around this point of the tree. */
interface ClaimLayer {
  readonly id: string;
  /** Stacking order of the modal layer it belongs to (0: page). */
  readonly order: number;
}
const ClaimLayerContext = createContext<ClaimLayer | null>(null);

/** An isolated claim world: claims inside never affect keycaps outside. */
export function KeyClaimRoot({ children }: { children: ReactNode }): React.JSX.Element {
  const [store] = useState(() => new ClaimStore());
  return (
    <ClaimStoreContext.Provider value={store}>
      <ClaimChainContext.Provider value={[]}>
        <ClaimLayerContext.Provider value={null}>{children}</ClaimLayerContext.Provider>
      </ClaimChainContext.Provider>
    </ClaimStoreContext.Provider>
  );
}

/**
 * Normalises the spellings keycaps use for the same physical key. Letters
 * fold to lower case: a cap draws `J` for the key a handler reads as `j`.
 */
export function claimKey(keys: string): string {
  const k = keys.trim();
  if (/^(esc|escape)$/i.test(k)) return "Esc";
  if (/^(↵|⏎|enter|return)$/i.test(k)) return "↵";
  if (/^\p{L}$/u.test(k)) return k.toLowerCase();
  return k;
}

/**
 * The physical keys one keycap label stands for. Compound labels list
 * alternatives, split by `/` (`h/Esc`, `J/K`) or by spaces (`H Esc`, `L ↵`,
 * `J K`, `l / ↵`). `/` alone, `type /`, and chords ending in `/` (`⌘/`) keep
 * their slash key. A leader sequence (`␣G C`, `Space Y`) is one binding.
 */
export function claimKeys(keys: string): readonly string[] {
  const label = keys.trim();
  if (label.startsWith("␣") || /^space\b/i.test(label)) return [label.replace(/\s+/g, "")];
  const tokens = label.split(/\s+/).filter((t) => t.length > 0);
  const out: string[] = [];
  tokens.forEach((token, i) => {
    // A spaced `/` between two keys separates them; at an edge it is the key.
    if (token === "/") {
      if (i > 0 && i < tokens.length - 1) return;
      out.push(token);
      return;
    }
    const parts = token.split("/");
    if (parts.length > 1 && parts.every((p) => p.length > 0)) out.push(...parts);
    else out.push(token);
  });
  if (out.length === 0) return [claimKey(label)];
  return [...new Set(out.map(claimKey))];
}

/**
 * The claim that owns `key` right now: only claims in the topmost modal layer
 * compete; among them the deepest wins, then the latest.
 */
export function claimOwner(claims: readonly Claim[], key: string): Claim | undefined {
  let top = 0;
  for (const c of claims) top = Math.max(top, c.layerOrder ?? 0);
  let owner: Claim | undefined;
  for (const c of claims) {
    if ((c.layerOrder ?? 0) < top) continue;
    if (!c.keys.includes(key)) continue;
    if (owner === undefined || c.depth >= owner.depth) owner = c;
  }
  return owner;
}

/**
 * Pure resolution of one keycap label against the active claims, given the
 * claims it sits inside (`chain`) and its innermost layer (`layerId`).
 * - `claimed`: some key of the label is owned by a claim the keycap is not in.
 * - `owned`: some key of the label is currently claimed at all.
 * - `hinted`: some key of the label is owned by a focused element inside the
 *   keycap's own layer — not the layer itself, not a nested or sibling layer.
 *   A claim hint (a modal footer `Esc · stop filter`) is live only then.
 */
export function resolveClaim(
  claims: readonly Claim[],
  chain: readonly string[],
  keys: string,
  layerId: string | null = null,
): { claimed: boolean; owned: boolean; hinted: boolean } {
  let claimed = false;
  let owned = false;
  let hinted = false;
  if (claims.length === 0) return { claimed, owned, hinted };
  for (const key of claimKeys(keys)) {
    const owner = claimOwner(claims, key);
    if (!owner) continue;
    owned = true;
    if (chain.includes(owner.id)) continue;
    claimed = true;
    if (!owner.layer && (owner.layerId ?? null) === layerId) hinted = true;
  }
  return { claimed, owned, hinted };
}

export function KeyClaim({
  keys,
  active,
  layer = false,
  layerOrder,
  children,
}: {
  keys: readonly string[];
  active: boolean;
  /**
   * A modal layer's own claim (`ModalLayer`). Keycaps inside see it as their
   * layer: footer claim hints describe only claims inside it, never the layer
   * itself or a layer opened above it.
   */
  layer?: boolean | undefined;
  /**
   * With `layer`: the modal's stacking order (`ModalLayer` passes its mount
   * order). Omitted, a layer (a dropdown menu) sits in its parent's stack slot.
   */
  layerOrder?: number | undefined;
  children: ReactNode;
}): React.JSX.Element {
  const id = useId();
  const store = useContext(ClaimStoreContext);
  const chain = useContext(ClaimChainContext);
  const outerLayer = useContext(ClaimLayerContext);
  const order = layer && layerOrder !== undefined ? layerOrder : (outerLayer?.order ?? 0);
  const layerId = layer ? id : (outerLayer?.id ?? null);
  const joined = keys.flatMap(claimKeys).join("\u0000");
  const depth = chain.length;
  useLayoutEffect(() => {
    if (!active) return;
    const claim: Claim = {
      id,
      keys: joined.split("\u0000"),
      depth,
      layer,
      layerId,
      layerOrder: order,
    };
    store.add(claim);
    return () => store.remove(claim);
  }, [active, id, joined, depth, layer, layerId, order, store]);
  const [chainValue, layerValue] = useChainValues(chain, id, layerId, order);
  return (
    <ClaimChainContext.Provider value={chainValue}>
      <ClaimLayerContext.Provider value={layerValue}>{children}</ClaimLayerContext.Provider>
    </ClaimChainContext.Provider>
  );
}

/** Stable context values, so keycaps below do not re-render on every parent render. */
function useChainValues(
  chain: readonly string[],
  id: string,
  layerId: string | null,
  order: number,
): [readonly string[], ClaimLayer | null] {
  const chainValue = useMemo(() => [...chain, id], [chain, id]);
  const layerValue = useMemo(
    () => (layerId === null ? null : { id: layerId, order }),
    [layerId, order],
  );
  return [chainValue, layerValue];
}

/**
 * Registers an open modal layer of stacking `order` in the nearest claim root
 * (layout effect: no frame where two modals both look topmost). `isTop` is
 * true while no later layer is open; `isTopNow` reads it at event time.
 */
export function useModalLayer(order: number): { isTop: boolean; isTopNow: () => boolean } {
  const store = useContext(ClaimStoreContext);
  const top = useSyncExternalStore(store.subscribe, store.topLayer, store.topLayer);
  useLayoutEffect(() => {
    store.addLayer(order);
    presentUiResponse("overlay");
    return () => store.removeLayer(order);
  }, [store, order]);
  return {
    // Before its layout effect registers it, a layer is the newest one.
    isTop: top === undefined || top <= order,
    isTopNow: () => store.topLayer() === order,
  };
}

/** Claim state of a keycap label in its current tree position. */
export function useKeyClaim(keys: string): { claimed: boolean; owned: boolean; hinted: boolean } {
  const store = useContext(ClaimStoreContext);
  const chain = useContext(ClaimChainContext);
  const layer = useContext(ClaimLayerContext);
  // Subscribe to this label's answer, not to every claim on the page.
  const snapshot = (): number => {
    const claim = resolveClaim(store.snapshot(), chain, keys, layer?.id ?? null);
    return (claim.claimed ? 1 : 0) | (claim.owned ? 2 : 0) | (claim.hinted ? 4 : 0);
  };
  const bits = useSyncExternalStore(store.subscribe, snapshot, snapshot);
  return { claimed: (bits & 1) !== 0, owned: (bits & 2) !== 0, hinted: (bits & 4) !== 0 };
}

/** True when another (focused) owner has claimed this keycap's key. */
export function useKeyClaimed(keys: string): boolean {
  return useKeyClaim(keys).claimed;
}
