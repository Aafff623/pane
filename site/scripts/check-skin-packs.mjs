// Check the archived packs and the empty catalogue served to older Pane builds.
//
//   node site/scripts/check-skin-packs.mjs          # local index vs local zips
//   node site/scripts/check-skin-packs.mjs --live   # ... and vs the deployed index
//
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const dir = join(here, "..", "..", "skins", "archive");
const publicIndex = JSON.parse(await readFile(join(here, "..", "public", "skins", "index.json"), "utf8"));
const LIVE_INDEX = "https://pane.threetwoa.live/skins/index.json";
const wantLive = process.argv.includes("--live");

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const index = JSON.parse(await readFile(join(dir, "index.json"), "utf8"));

let failed = !Array.isArray(publicIndex.packs) || publicIndex.packs.length !== 0;
const local = new Map();
for (const pack of index.packs ?? []) {
  const file = pack.url.split("/").pop();
  const bytes = await readFile(join(dir, file));
  const sizeOk = bytes.length === pack.size;
  const shaOk = sha256(bytes) === pack.sha256;
  local.set(pack.id, pack);
  if (!sizeOk || !shaOk) failed = true;
  console.log(
    `${pack.id.padEnd(8)} v${pack.version}  ${sizeOk ? "size ok" : `size ${bytes.length} != ${pack.size}`}  ${shaOk ? "sha ok" : "sha MISMATCH"}  ${file}`,
  );
}
if (!local.size) {
  console.error("index.json lists no packs");
  failed = true;
}

if (wantLive) {
  console.log(`\nlive index: ${LIVE_INDEX}`);
  try {
    const res = await fetch(LIVE_INDEX, { cache: "no-store" });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const deployed = await res.json();
    if (!Array.isArray(deployed.packs) || deployed.packs.length) {
      console.error("The deployed skin catalogue is not empty");
      failed = true;
    }
  } catch (error) {
    console.error(`live check failed: ${String(error)}`);
    failed = true;
  }
}

console.log(
  failed
    ? "\nFAIL: skin archive or published catalogue check failed."
    : "\nOK: archived packs are intact and the checked catalogue is empty.",
);
process.exit(failed ? 1 : 0);
