// Collects the licenses of everything that is part of the application.
// Writes THIRD-PARTY-LICENSES.txt, which every package contains.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const isLicense = (name) => /^(licen[sc]e|copying|notice|copyright|unlicense|ofl)/i.test(name);

function texts(folder) {
  const found = [];
  for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
    const full = path.join(folder, entry.name);
    if (entry.isFile() && isLicense(entry.name)) found.push(fs.readFileSync(full, "utf8").trim());
    else if (entry.isDirectory() && /^licenses?$/i.test(entry.name))
      for (const name of fs.readdirSync(full)) {
        const file = path.join(full, name);
        if (fs.statSync(file).isFile()) found.push(fs.readFileSync(file, "utf8").trim());
      }
  }
  return found;
}

function crates() {
  const target = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/host: (.*)/)[1].trim();
  const args = ["metadata", "--format-version", "1", "--locked", "--filter-platform", target];
  const metadata = JSON.parse(execFileSync("cargo", args, { encoding: "utf8", maxBuffer: 1 << 28 }));
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const own = new Set(metadata.workspace_members);
  const seen = new Set();
  const visit = (id) => {
    if (seen.has(id)) return;
    seen.add(id);
    for (const dep of nodes.get(id).deps) if (dep.dep_kinds.some(({ kind }) => kind === null)) visit(dep.pkg);
  };
  own.forEach(visit);
  return metadata.packages
    .filter(({ id }) => seen.has(id) && !own.has(id))
    .map(({ name, version, license, repository, manifest_path }) => ({
      name: `${name} ${version}`,
      license: license ?? "see below",
      repository,
      texts: texts(path.dirname(manifest_path)),
    }));
}

function packages() {
  const { packages: all } = JSON.parse(fs.readFileSync("package-lock.json", "utf8"));
  return Object.entries(all)
    .filter(([folder, item]) => folder && !item.dev && fs.existsSync(folder))
    .map(([folder, item]) => ({
      name: `${folder.replace(/^.*node_modules\//, "")} ${item.version}`,
      license: item.license,
      repository: null,
      texts: texts(folder),
    }));
}

// Many projects share the same text, so each is printed once.
const byText = new Map();
const list = [];
for (const item of [...crates(), ...packages()].sort((a, b) => a.name.localeCompare(b.name))) {
  list.push(`${item.name} (${item.license})${item.repository ? ` ${item.repository}` : ""}`);
  for (const text of item.texts) byText.set(text, [...(byText.get(text) ?? []), item.name]);
}
const line = "=".repeat(78);
const output = [
  "ApiOTeam contains the following software. The license texts are below.",
  "",
  ...list,
  ...[...byText].map(([text, names]) => `\n${line}\n${names.join(", ")}\n${line}\n\n${text}`),
  "",
].join("\n");
fs.writeFileSync("THIRD-PARTY-LICENSES.txt", output.replaceAll("\r\n", "\n"));
console.log(`${list.length} components, ${byText.size} texts`);
