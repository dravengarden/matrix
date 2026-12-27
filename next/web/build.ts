import { assets } from "./assets.ts";
for (const [name, file] of await assets()) {
  await Bun.write(import.meta.dir + "/../target/web/" + name, file);
}
