import { createServer } from "node:http";
const page = "p".repeat(65_536), small = "s".repeat(2048);
createServer((request, response) => {
  if (request.url === "/follow") {
    response.writeHead(200, { "content-type": "application/x-ndjson" });
    const timer = setInterval(() => { response.write(`{"at":${Date.now()},"text":"${"t".repeat(300)}"}\n`); }, 60);
    response.on("close", () => clearInterval(timer));
    return;
  }
  request.resume();
  request.on("end", () => response.writeHead(200, { "content-type": "application/json" }).end(request.url === "/page" ? page : small));
}).listen(8081, "127.0.0.1");
