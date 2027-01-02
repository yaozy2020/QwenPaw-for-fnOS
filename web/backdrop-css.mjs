import postcss from 'postcss';

/**
 * Lightning CSS（Vite 8 的 CSS 压缩器）把 `-webkit-backdrop-filter` 与 `backdrop-filter`
 * 当成同一属性，同一规则里只保留靠后的一条。共享层把标准声明写在前面，压缩后只剩前缀版本，
 * 而现役 Chrome 与 Firefox 只认标准属性，模糊效果会整体失效。
 * 这里按前缀声明补回同值的标准声明；已经成对出现的不动。
 */
export function restoreStandardBackdropFilter(css) {
  const root = postcss.parse(css);
  let restored = 0;
  root.walkDecls('-webkit-backdrop-filter', (decl) => {
    const next = decl.next();
    if (next?.type === 'decl' && next.prop === 'backdrop-filter' && next.value === decl.value) return;
    decl.cloneAfter({ prop: 'backdrop-filter' });
    restored += 1;
  });
  return { css: root.toString(), restored };
}
