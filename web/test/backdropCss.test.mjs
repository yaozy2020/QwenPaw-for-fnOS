import test from "node:test";
import assert from "node:assert/strict";
import { restoreStandardBackdropFilter } from "../backdrop-css.mjs";

test("standard backdrop-filter is restored after every prefixed-only declaration", () => {
  const { css, restored } = restoreStandardBackdropFilter(
    ".a{-webkit-backdrop-filter:blur(22px) saturate(160%);color:red}.b{color:blue}.c{-webkit-backdrop-filter:none}",
  );
  assert.equal(restored, 2);
  assert.equal(css, ".a{-webkit-backdrop-filter:blur(22px) saturate(160%);backdrop-filter:blur(22px) saturate(160%);color:red}"
    + ".b{color:blue}.c{-webkit-backdrop-filter:none;backdrop-filter:none}");
});

test("paired declarations and @supports preludes stay untouched", () => {
  const input = "@supports not ((backdrop-filter:blur(1px)) or (-webkit-backdrop-filter:blur(1px))){.a{background:red}}"
    + ".c{-webkit-backdrop-filter:none;backdrop-filter:none}"
    + "@media (prefers-reduced-transparency:reduce){.d{-webkit-backdrop-filter:none;backdrop-filter:none}}";
  const { css, restored } = restoreStandardBackdropFilter(input);
  assert.equal(restored, 0);
  assert.equal(css, input);
});

test("a prefixed declaration followed by a different standard value keeps the standard one", () => {
  const { css, restored } = restoreStandardBackdropFilter(".a{-webkit-backdrop-filter:blur(4px);backdrop-filter:blur(8px)}");
  assert.equal(restored, 1);
  assert.equal(css, ".a{-webkit-backdrop-filter:blur(4px);backdrop-filter:blur(4px);backdrop-filter:blur(8px)}");
});
