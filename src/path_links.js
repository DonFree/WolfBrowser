// Link plain drive paths, including text inserted after load (e.g. Gmail).
(() => {
  if (window !== top || !['https:', 'http:', 'file:'].includes(location.protocol)) return;
  const openTab = window.open.bind(window);
  const links = new WeakMap();
  const lookup = links.get.bind(links);
  function activate(e) {
    if (!e.isTrusted || e.altKey || e.button !== (e.type === 'click' ? 0 : 1)) return;
    const path = lookup(e.target);
    if (!path) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    openTab('https://local-path.wolfb.invalid/#__PATH_KEY__/' + path, '_blank', 'noopener');
  }
  window.addEventListener('click', activate, true);
  window.addEventListener('auxclick', activate, true);

  const skip = 'a,button,script,style,noscript,textarea,select,input,template,svg,math,[role="textbox"],[role="link"]';
  const start = /(?<![a-zA-Z0-9_./\\])[a-zA-Z]:[\\/]/g;
  const quotes = new Map([['"', '"'], ["'", "'"], ['「','」'], ['『','』'], ['“','”']]);
  function linkify(node) {
    let text = node.data;
    if (!text.includes(':\\') && !text.includes(':/') && node.nextSibling?.nodeName !== 'WBR') return;
    const parent = node.parentElement;
    if (!parent || parent.isContentEditable || parent.closest(skip)) return;
    // Mail clients insert optional breaks even inside a date or filename.
    // Map offsets back to the original nodes so real line breaks stay intact.
    const parts = [{node, offset: 0}];
    let next = node.nextSibling;
    while (next?.nodeName === 'WBR' && next.nextSibling?.nodeType === Node.TEXT_NODE) {
      next = next.nextSibling;
      parts.push({node: next, offset: text.length});
      text += next.data;
      next = next.nextSibling;
    }
    const starts = [...text.matchAll(start)];
    // Work backwards so wrapping a later path never shifts an earlier offset.
    for (let i = starts.length - 1; i >= 0; --i) {
      const pos = starts[i].index;
      let path = text.slice(pos, starts[i + 1]?.index);
      // Quoted paths can contain spaces and punctuation. For prose, stop at
      // sentence boundaries or at the first space after a file extension.
      const quote = quotes.get(text[pos - 1]);
      if (quote && path.includes(quote)) path = path.slice(0, path.indexOf(quote));
      else {
        path = path.split(/[\r\n、。；，,;」』”]|[ \t]+(?:[|—–]|[-=]>)/, 1)[0];
        path = path.replace(/(\.[a-zA-Z0-9]{1,12})(?:\s+|[をにはがでとへ]).*$/s, '$1');
        path = path.trimEnd().replace(/[.）】\]},]+$/, '');
        if (path.endsWith(')') && !path.includes('(')) path = path.slice(0, -1);
      }
      path = path.slice(0, 3) + path.slice(3).split(/[\x00-\x1f<>:"|?*]/, 1)[0].trimEnd();
      if (path.length === 3 && /\S/.test(text[pos + 3] || '')) continue;
      if (!path.isWellFormed()) continue;
      const urlPath = path.slice(0, 3).replace('\\', '/') +
        path.slice(3).split(/[\\/]/).map(encodeURIComponent).join('/');
      const link = document.createElement('a');
      link.href = 'file:///' + urlPath;
      link.target = '_blank';
      link.rel = 'noopener noreferrer';
      link.style.textDecoration = 'underline';
      links.set(link, urlPath);
      const from = parts.findLast(p => p.offset <= pos);
      const to = parts.findLast(p => p.offset < pos + path.length);
      const range = document.createRange();
      range.setStart(from.node, pos - from.offset);
      range.setEnd(to.node, pos + path.length - to.offset);
      link.append(range.extractContents());
      range.insertNode(link);
    }
  }

  function scan(root) {
    if (root.nodeType === Node.TEXT_NODE) return linkify(root);
    if (root.nodeType !== Node.ELEMENT_NODE) return;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const candidates = [];
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      if (n.data.includes(':') || n.nextSibling?.nodeName === 'WBR') candidates.push(n);
    }
    for (const n of candidates) if (n.isConnected) linkify(n);
  }
  document.addEventListener('DOMContentLoaded', () => {
    if (!document.body || document.designMode === 'on') return;
    scan(document.body);
    new MutationObserver(records => {
      const added = new Set();
      for (const r of records) {
        if (r.type === 'characterData') added.add(r.target);
        else for (const n of r.addedNodes) added.add(n);
      }
      for (const n of added) if (n.isConnected) scan(n);
    }).observe(document.body, {subtree: true, childList: true, characterData: true});
  }, {once: true});
})();
