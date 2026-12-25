import { join } from "node:path";
import { main } from "../../deploy";

process.exit(await main(process.argv.slice(2), join(import.meta.dir, "fake-wrangler.ts")));
