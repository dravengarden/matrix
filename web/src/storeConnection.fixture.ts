import { PRODUCT_SYNC_SUBPROTOCOL } from "./productSyncDatabase.ts";

export class FakeSocket extends EventTarget {
  static CONNECTING = 0;
  static OPEN = 1;
  static CLOSING = 2;
  static CLOSED = 3;
  static all: FakeSocket[] = [];
  readyState = FakeSocket.CONNECTING;
  protocol = "";
  sent: string[] = [];
  onopen: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  constructor(public url: string, public protocols: string[]) {
    super();
    FakeSocket.all.push(this);
  }
  send(data: string): void {
    this.sent.push(data);
  }
  close(): void {
    this.readyState = FakeSocket.CLOSED;
  }
  /** The server accepts the upgrade with the product sync subprotocol. */
  accept(): void {
    this.readyState = FakeSocket.OPEN;
    this.protocol = PRODUCT_SYNC_SUBPROTOCOL;
    this.onopen?.(new Event("open"));
  }
  /** The server sends one Outbound frame. */
  receive(frame: unknown): void {
    this.onmessage?.({ data: JSON.stringify(frame) } as MessageEvent);
  }
  /** The server ends this socket. */
  drop(code = 1006, wasClean = false): void {
    this.readyState = FakeSocket.CLOSED;
    this.onclose?.({ code, wasClean, reason: "" } as CloseEvent);
  }
}
