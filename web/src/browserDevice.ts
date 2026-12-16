import "../device-proof.js";
import { readNativeGlobal } from "./nativeBridge";

interface BrowserDevice {
  proof(url: string, method?: string): Promise<string>;
  resetChallenge(): void;
  clearChallengeCooldown?(): void;
  install(): void;
}

function device(): BrowserDevice {
  return readNativeGlobal<BrowserDevice>("MatrixDeviceProof", "CowboyDeviceProof")!;
}

export function installBrowserDevice(): void {
  device().install();
}

export async function browserDeviceProtocol(url: string): Promise<string> {
  return `cowboy-device.${await device().proof(url)}`;
}

export function resetBrowserDeviceChallenge(): void {
  device().resetChallenge();
}

export function clearBrowserDeviceChallengeCooldown(): void {
  device()?.clearChallengeCooldown?.();
}
