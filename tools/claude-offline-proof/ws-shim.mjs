// Stands for the `ws` package in the copied launcher: the same frames as JSON
// lines over a loopback socket. Only the transport to the target is replaced.
import { EventEmitter } from "node:events";
import { createConnection } from "node:net";
import { createInterface } from "node:readline";

export default class WebSocket extends EventEmitter {
  constructor(url, { headers }) {
    super();
    const { hostname, port } = new URL(url);
    this.socket = createConnection({ host: hostname, port: Number(port) });
    this.socket.on("connect", () => {
      this.send(JSON.stringify(headers));
      this.emit("open");
    });
    this.socket.on("error", (error) => this.emit("error", error));
    this.socket.on("close", () => this.emit("close"));
    createInterface({ input: this.socket }).on("line", (line) =>
      this.emit("message", Buffer.from(line)),
    );
  }

  send(text) {
    this.socket.write(text + "\n");
  }

  close() {
    this.socket.end();
  }

  terminate() {
    this.socket.destroy();
  }
}
