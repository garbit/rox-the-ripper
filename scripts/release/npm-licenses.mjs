// Prints the licences of the JavaScript packages built into the window, for
// THIRD-PARTY-LICENSES.txt. Reads the output of
// `pnpm licenses list --prod --json` on standard input.
//
// third-party-licenses.sh runs this; it is not meant to be run by hand.
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

// Packages published without their licence's text, and the package of the
// same project whose text applies to them.
const TEXT_FROM = [{ prefix: "@tauri-apps/", source: "@tauri-apps/api" }];

const RULE = "-".repeat(80);

function licenceFiles(dir) {
  return readdirSync(dir)
    .filter((name) => /^(licen[cs]e|copying|notice)/i.test(name) && !name.endsWith(".spdx"))
    .sort()
    .map((name) => readFileSync(join(dir, name), "utf8").replace(/^\s*\n/, "").trimEnd());
}

const listed = JSON.parse(readFileSync(0, "utf8"));
const packages = Object.entries(listed)
  .flatMap(([licence, entries]) => entries.map((entry) => ({ ...entry, licence })))
  .sort((a, b) => a.name.localeCompare(b.name));
if (packages.length === 0) throw new Error("pnpm listed no packages; has `pnpm install` run?");

const texts = new Map(packages.map((entry) => [entry.name, licenceFiles(entry.paths[0])]));

console.log("JAVASCRIPT PACKAGES\n===================\n");
for (const entry of packages) {
  let text = texts.get(entry.name);
  if (text.length === 0) {
    const source = TEXT_FROM.find(({ prefix }) => entry.name.startsWith(prefix))?.source;
    text = texts.get(source) ?? [];
  }
  if (text.length === 0) {
    throw new Error(
      `${entry.name} comes without its licence's text; name the package whose text applies in TEXT_FROM`,
    );
  }
  const home = entry.homepage ? `  ${entry.homepage}` : "";
  console.log(RULE);
  console.log(`${entry.name} ${entry.versions.join(", ")} (${entry.licence})${home}\n`);
  console.log(`${text.join("\n\n")}\n`);
}
