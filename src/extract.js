// Called only by a WolfB copy command. Never copy form values or page scripts.
(mode => {
  const skip = 'script,style,noscript,template,form input,button,textarea,select,input,iframe,object,embed,[hidden],[aria-hidden="true"],[contenteditable]:not([contenteditable="false"])';
  let root;
  if (mode === 'selection') {
    const sel = window.getSelection();
    if (!sel || sel.isCollapsed || !sel.rangeCount) return null;
    const range = sel.getRangeAt(0);
    root = range.cloneContents();
    let parent = range.commonAncestorContainer;
    if (parent.nodeType === 3) parent = parent.parentElement;
    if (parent?.closest(skip)) return null;
    // cloneContents omits common ancestors, including a fully selected link.
    while (parent?.matches('strong,b,em,i,a,code,s,del,h1,h2,h3,h4,h5,h6,pre')) {
      const wrapper = parent.cloneNode(false);
      wrapper.append(root);
      root = wrapper;
      parent = parent.parentElement;
    }
  } else {
    const article = document.querySelector('main, [role=main], article');
    root = article || document.body;
  }
  if (!root) return null;
  const md = mode !== 'text';
  const block = s => s.trim() ? '\n\n' + s.trim() + '\n\n' : '';
  const escape = s => s.replace(/[\\`*_[\]<>~]/g, '\\$&');
  const raw = el => {
    const clone = el.cloneNode(true);
    for (const node of clone.querySelectorAll(skip)) node.remove();
    return clone.textContent;
  };
  function visit(el, depth) {
    if (depth > 128) throw new Error('too deep');
    if (el.nodeType === 3) {
      const s = el.data.replace(/[\t\n\r ]+/g, ' ');
      return md ? escape(s) : s;
    }
    if (el.nodeType !== 1 && el.nodeType !== 11) return '';
    if (el.matches?.(skip) || (mode !== 'selection' && el.matches?.('nav,aside,footer'))) return '';
    const tag = el.localName;
    if (tag === 'br') return '\n';
    if (tag === 'pre' || tag === 'code') {
      const value = raw(el);
      if (!md) return tag === 'pre' ? block(value) : value;
      const ticks = '`'.repeat(Math.max(tag === 'pre' ? 3 : 1, ...(value.match(/`+/g)||[]).map(m => m.length+1)));
      if (tag === 'pre') return block(ticks+'\n'+value.replace(/\n$/, '')+'\n'+ticks);
      return ticks + (value.startsWith('`') || value.endsWith('`') ? ' '+value+' ' : value) + ticks;
    }
    const walk = c => visit(c,depth+1);
    if (tag === 'ul' || tag === 'ol') {
      return block(Array.from(el.children).filter(li=>li.matches('li')&&!li.matches(skip))
        .map((li,i)=>(tag==='ol' ? (el.start+i)+'. ' : '- ')+walk(li).trim().replace(/\n+/g,'\n  ')).join('\n'));
    }
    if (tag === 'table') {
      const rows = Array.from(el.rows).filter(r=>!r.closest(skip)).map(r=>
        Array.from(r.cells).map(c=>walk(c).trim().replace(/\n+/g,' ')));
      if (!rows.length) return '';
      if (!md) return block(rows.map(r=>r.join('\t')).join('\n'));
      const width = Math.max(...rows.map(r=>r.length));
      const lines = rows.map(r=>'| '+Array.from({length:width},(_,i)=>(r[i]||'').replace(/\|/g,'\\|')).join(' | ')+' |');
      lines.splice(1,0,'| '+'--- | '.repeat(width).trim());
      return block(lines.join('\n'));
    }
    const s = Array.from(el.childNodes,walk).join('');
    if (tag === 'img') return md ? escape(el.alt||'') : el.alt||'';
    if (!s.trim()) return s;
    if (md) {
      if (/^h[1-6]$/.test(tag)) return block('#'.repeat(+tag[1])+' '+s);
      if (tag === 'strong' || tag === 'b') return '**'+s+'**';
      if (tag === 'em' || tag === 'i') return '*'+s+'*';
      if (tag === 'del' || tag === 's') return '~~'+s+'~~';
      if (tag === 'blockquote') return block('> '+s.trim().replace(/\n/g,'\n> '));
      if (tag === 'a' && el.hasAttribute('href')) {
        try {
          const url = new URL(el.getAttribute('href'),document.baseURI);
          if (['https:','http:','mailto:'].includes(url.protocol))
            return '['+s+']('+url.href.replace(/\(/g,'%28').replace(/\)/g,'%29')+')';
        } catch {}
      }
    }
    return /^(p|h[1-6]|section|article|main|blockquote|div|header|footer|figure|figcaption|dt|dd|address)$/.test(tag) ? block(s) : s;
  }
  const result = visit(root,0).trim().replace(/\n{3,}/g,'\n\n');
  return result.length <= 4000000 ? result : null;
})
