#!/usr/bin/env node
// Read-only console byte budget and single-file gate. No dependency installation
// and no writes: compression happens in memory with the same parameters build.sh uses.
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

const DEFAULT_DIST = fileURLToPath(new URL("../web/dist/", import.meta.url));

// Budgets leave at least 15% headroom over the current build (auth-callback has far more)
// so ordinary feature work does not trip the gate; exceeding them requires an explicit decision.
export const BUDGETS = {
  indexRaw: 460800,
  indexGzip: 143360,
  indexBrotli: 122880,
  inlineCss: 81920,
  authCallbackRaw: 20480,
};

const PLACEHOLDERS = ["/*__INLINE_CSS__*/", "//__INLINE_JS__", "__BUILD_ID__"];

function compressedSizes(bytes) {
  return {
    gzip: gzipSync(bytes, { level: 9 }).length,
    brotli: brotliCompressSync(bytes, {
      params: { [constants.BROTLI_PARAM_QUALITY]: 11 },
    }).length,
  };
}

// Walk markup outside script/style bodies and comments so literal tags inside inline
// code cannot be mistaken for external references.
function externalReferences(html) {
  const references = [];
  let cursor = 0;
  while (cursor < html.length) {
    const next = html.indexOf("<", cursor);
    if (next < 0) break;
    if (html.startsWith("<!--", next)) {
      const end = html.indexOf("-->", next + 4);
      cursor = end < 0 ? html.length : end + 3;
      continue;
    }
    const tag = /^<(script|style|link|img)\b([^>]*)>/i.exec(html.slice(next, next + 4096));
    if (!tag) {
      cursor = next + 1;
      continue;
    }
    const [, name, attributes] = tag;
    const lower = name.toLowerCase();
    const reference = /\b(?:href|src)\s*=\s*["']?([^"'\s>]+)/i.exec(attributes);
    if (reference && !reference[1].startsWith("data:")) {
      references.push(`<${lower}> ${reference[1].slice(0, 120)}`);
    }
    if (lower === "script" || lower === "style") {
      const close = html.toLowerCase().indexOf(`</${lower}>`, next + tag[0].length);
      cursor = close < 0 ? html.length : close + lower.length + 3;
      continue;
    }
    cursor = next + tag[0].length;
  }
  return references;
}

function inlineStyleBytes(html) {
  let total = 0;
  const pattern = /<style\b[^>]*>([\s\S]*?)<\/style>/gi;
  for (const match of html.matchAll(pattern)) total += Buffer.byteLength(match[1]);
  return total;
}

export function checkPanelBudget({ dist = DEFAULT_DIST, budgets = BUDGETS } = {}) {
  const errors = new Set();
  const sizes = {};
  const read = (name) => {
    const file = path.join(dist, name);
    try {
      return readFileSync(file);
    } catch (cause) {
      errors.add(`${name} is missing under ${dist}: ${cause.code ?? cause.message}`);
      return null;
    }
  };

  const index = read("index.html");
  if (index) {
    const html = index.toString("utf8");
    const compressed = compressedSizes(index);
    sizes.indexRaw = index.length;
    sizes.indexGzip = compressed.gzip;
    sizes.indexBrotli = compressed.brotli;
    sizes.inlineCss = inlineStyleBytes(html);
    for (const [key, limit] of [
      ["indexRaw", budgets.indexRaw],
      ["indexGzip", budgets.indexGzip],
      ["indexBrotli", budgets.indexBrotli],
      ["inlineCss", budgets.inlineCss],
    ]) {
      if (sizes[key] > limit) errors.add(`index.html ${key} ${sizes[key]} exceeds ${limit}`);
    }
    if (sizes.inlineCss === 0) errors.add("index.html has no inline <style> block");
    for (const placeholder of PLACEHOLDERS) {
      if (html.includes(placeholder)) errors.add(`index.html still contains ${placeholder}`);
    }
    for (const reference of externalReferences(html)) {
      errors.add(`index.html references an external resource: ${reference}`);
    }
  }

  const callback = read("auth-callback.html");
  if (callback) {
    const html = callback.toString("utf8");
    sizes.authCallbackRaw = callback.length;
    if (sizes.authCallbackRaw > budgets.authCallbackRaw) {
      errors.add(`auth-callback.html raw ${sizes.authCallbackRaw} exceeds ${budgets.authCallbackRaw}`);
    }
    for (const reference of externalReferences(html)) {
      errors.add(`auth-callback.html references an external resource: ${reference}`);
    }
  }

  return { ok: errors.size === 0, dist, budgets, sizes, errors: [...errors] };
}

function main(argv) {
  let dist = DEFAULT_DIST;
  let json = false;
  for (let index = 0; index < argv.length; index++) {
    if (argv[index] === "--dist" && argv[index + 1]) dist = path.resolve(argv[++index]);
    else if (argv[index] === "--json") json = true;
    else if (argv[index] === "--help") {
      console.log("Usage: node scripts/check-panel-budget.mjs [--dist DIR] [--json]");
      return;
    } else throw new Error(`unknown or incomplete argument: ${argv[index]}`);
  }
  const report = checkPanelBudget({ dist });
  if (json) console.log(JSON.stringify(report, null, 2));
  else {
    const { sizes, budgets } = report;
    console.log(`Console budget for ${report.dist}`);
    for (const [key, limit] of Object.entries(budgets)) {
      const actual = sizes[key];
      console.log(`  ${key}: ${actual ?? "missing"} / ${limit}`);
    }
    for (const message of report.errors) console.error(`ERROR ${message}`);
    console.log(report.ok ? "Console byte budget passed" : "Console byte budget failed");
  }
  if (!report.ok) process.exitCode = 1;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { main(process.argv.slice(2)); }
  catch (cause) { console.error(cause.message); process.exitCode = 1; }
}
