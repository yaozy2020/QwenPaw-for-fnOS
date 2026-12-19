import { existsSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const web = resolve(dirname(fileURLToPath(import.meta.url)));
const repositoryRoot = resolve(web, "..");

const chromiumExecutables = {
  linux: ["chrome-linux/chrome"],
  darwin: ["chrome-mac/Chromium.app/Contents/MacOS/Chromium", "chrome-mac/Chromium.app/Contents/MacOS/Google Chrome for Testing"],
  win32: ["chrome-win/chrome.exe"],
};

function projectChromium() {
  const browsersRoot = process.env.PLAYWRIGHT_BROWSERS_PATH
    && process.env.PLAYWRIGHT_BROWSERS_PATH !== "0"
    ? resolve(repositoryRoot, process.env.PLAYWRIGHT_BROWSERS_PATH)
    : join(repositoryRoot, "build", "playwright-browsers");
  if (!existsSync(browsersRoot)) return null;
  let entries;
  try {
    entries = readdirSync(browsersRoot);
  } catch {
    return null;
  }
  for (const entry of entries.filter(name => name.startsWith("chromium-")).sort().reverse()) {
    for (const relative of chromiumExecutables[process.platform] || []) {
      const candidate = join(browsersRoot, entry, relative);
      if (existsSync(candidate)) return candidate;
    }
  }
  return null;
}

export function resolveChromiumExecutable() {
  const explicit = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE;
  if (explicit) return explicit;
  const project = projectChromium();
  if (project) return project;
  return existsSync("/usr/bin/chromium") ? "/usr/bin/chromium" : null;
}

export const projectBuildRoot = join(repositoryRoot, "build");

