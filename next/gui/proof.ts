// web/device-proof.js supplies the signature for the original server.
// The offline marker is consumed locally by Line and never put on a socket.

type Proof = (url: string, method?: string) => Promise<string>;
export function socketProof(proof: Proof, cached: () => boolean): Proof {
  return async (url, method) => {
    try {
      return await proof(url, method);
    } catch (error) {
      const address = new URL(url);
      if (
        address.pathname === "/ws" &&
        /^wss?:$/.test(address.protocol) &&
        error instanceof Error &&
        "cowboyFailureKind" in error &&
        ["timeout", "network", "gateway"].some((kind) => kind === error["cowboyFailureKind"]) &&
        cached()
      )
        return "offline";
      throw error;
    }
  };
}

interface Device {
  install(): void;
  proof: Proof;
}
declare global {
  var CowboyDeviceProof: Device | undefined;
}
export function signedTransport(cached: () => boolean): void {
  const device = globalThis.CowboyDeviceProof;
  if (device === undefined) return;
  device.install();
  device.proof = socketProof(device.proof.bind(device), cached);
}
