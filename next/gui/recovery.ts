// The adapter can start before the page mounts. Keep the current choices
// available to the page, even if it missed the initial change event.
export interface Recovery {
  approval: { text: string; close(dismiss: boolean): void };
  missing: { key: string; valid(): boolean; end(): Promise<void> };
  paid: { text: string; files: number; choose(send: boolean): Promise<void> };
}

const host = globalThis as typeof globalThis & { matrixRecovery?: Partial<Recovery> };

function update(value: Partial<Recovery>): void {
  host.matrixRecovery = value;
  host.dispatchEvent(new Event("matrix-recovery"));
}

export function offer<K extends keyof Recovery>(name: K, value: Recovery[K]): () => void {
  update({ ...host.matrixRecovery, [name]: value });
  return () => {
    // An older connection must not withdraw its replacement's choice.
    if (host.matrixRecovery?.[name] !== value) return;
    const next = { ...host.matrixRecovery };
    delete next[name];
    update(next);
  };
}
