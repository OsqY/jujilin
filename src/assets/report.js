(function () {
  const root = document.documentElement;
  const themeKey = 'jujilin-theme';
  const sidebarKey = 'jujilin-sidebar';
  const viewKey = 'jujilin-view';
  const isMobile = () => window.matchMedia('(max-width: 900px)').matches;

  function isEditableTarget(el) {
    if (!el) return false;
    const tag = el.tagName;
    return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || el.isContentEditable;
  }

  // ---------- Theme Toggle (localStorage -> data-default-theme -> OS prefers-color-scheme) ----------
  try {
    const saved = localStorage.getItem(themeKey);
    const def = root.getAttribute('data-default-theme') || 'auto';
    if (saved === 'dark' || saved === 'light') {
      root.setAttribute('data-theme', saved);
    } else if (def === 'dark' || def === 'light') {
      root.setAttribute('data-theme', def);
    } else if (window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches) {
      root.setAttribute('data-theme', 'dark');
    }
  } catch (_) {}

  const themeBtn = document.getElementById('theme-toggle');
  if (themeBtn) {
    const darkLbl = themeBtn.getAttribute('data-label-dark') || 'Dark Mode';
    const lightLbl = themeBtn.getAttribute('data-label-light') || 'Light Mode';
    const syncLabel = () => {
      themeBtn.textContent = root.getAttribute('data-theme') === 'dark' ? lightLbl : darkLbl;
    };
    syncLabel();
    themeBtn.addEventListener('click', () => {
      const next = root.getAttribute('data-theme') === 'dark' ? 'light' : 'dark';
      root.setAttribute('data-theme', next);
      try { localStorage.setItem(themeKey, next); } catch (_) {}
      syncLabel();
    });
  }

  // ---------- Collapsible Left Sidebar ----------
  const sidebarBtn = document.getElementById('sidebar-toggle');
  const backdrop = document.getElementById('sidebar-backdrop');

  function setSidebar(state, persist) {
    root.setAttribute('data-sidebar', state);
    if (sidebarBtn) {
      sidebarBtn.setAttribute('aria-expanded', state === 'open' ? 'true' : 'false');
    }
    if (persist && !isMobile()) {
      try { localStorage.setItem(sidebarKey, state); } catch (_) {}
    }
  }

  if (isMobile()) {
    setSidebar('collapsed', false);
  } else {
    try {
      const savedSidebar = localStorage.getItem(sidebarKey);
      if (savedSidebar === 'open' || savedSidebar === 'collapsed') {
        setSidebar(savedSidebar, false);
      }
    } catch (_) {}
  }

  if (sidebarBtn) {
    sidebarBtn.addEventListener('click', () => {
      const next = root.getAttribute('data-sidebar') === 'open' ? 'collapsed' : 'open';
      setSidebar(next, true);
    });
  }

  if (backdrop) {
    backdrop.addEventListener('click', () => setSidebar('collapsed', false));
  }

  // ---------- Sub-chapter Tree Collapse ----------
  document.querySelectorAll('[data-toc-toggle]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const item = btn.closest('.toc-item');
      if (!item) return;
      const collapsed = item.classList.toggle('collapsed');
      btn.setAttribute('aria-expanded', collapsed ? 'false' : 'true');
    });
  });

  // ---------- Sidebar Search Filter ----------
  const tocSearch = document.getElementById('toc-search');
  if (tocSearch) {
    tocSearch.addEventListener('input', () => {
      const q = tocSearch.value.trim().toLowerCase();
      document.querySelectorAll('.toc-item').forEach((item) => {
        const chapterText = (item.querySelector('.toc-link')?.textContent || '').toLowerCase();
        const subItems = item.querySelectorAll('.sub-item');
        let anySubMatch = false;

        subItems.forEach((sub) => {
          const match = !q || sub.textContent.toLowerCase().includes(q);
          sub.style.display = match ? '' : 'none';
          if (match) anySubMatch = true;
        });

        const chapterMatch = !q || chapterText.includes(q) || anySubMatch;
        item.style.display = chapterMatch ? '' : 'none';
        if (q && anySubMatch) {
          item.classList.remove('collapsed');
        }
      });
    });
  }

  // ---------- Book View vs Scroll View ----------
  const viewBtn = document.getElementById('view-toggle');
  function setView(mode, persist) {
    root.setAttribute('data-view', mode);
    if (viewBtn) {
      const allLbl = viewBtn.getAttribute('data-label-all') || 'All Chapters';
      const bookLbl = viewBtn.getAttribute('data-label-book') || 'Book View';
      viewBtn.textContent = mode === 'book' ? allLbl : bookLbl;
    }
    if (persist) {
      try { localStorage.setItem(viewKey, mode); } catch (_) {}
    }
  }

  try {
    const savedView = localStorage.getItem(viewKey);
    if (savedView === 'book' || savedView === 'scroll') {
      setView(savedView, false);
    }
  } catch (_) {}

  if (viewBtn) {
    viewBtn.addEventListener('click', () => {
      const next = root.getAttribute('data-view') === 'book' ? 'scroll' : 'book';
      setView(next, true);
    });
  }

  // ---------- Chapter Activation & Pager ----------
  const chapters = Array.from(document.querySelectorAll('[data-chapter]'));
  const chapterIds = chapters.map((el) => el.getAttribute('data-chapter'));
  const prevBtn = document.getElementById('prev-chapter');
  const nextBtn = document.getElementById('next-chapter');
  const prevTitleEl = document.getElementById('prev-chapter-title');
  const nextTitleEl = document.getElementById('next-chapter-title');
  let activeId = chapterIds[0] || '';

  function activateChapter(id, scrollTargetId, updateHash) {
    const idx = chapterIds.indexOf(id);
    if (idx === -1) return;
    activeId = id;

    chapters.forEach((sec) => {
      sec.classList.toggle('active', sec.getAttribute('data-chapter') === id);
    });

    document.querySelectorAll('.toc-link').forEach((link) => {
      const isActive = link.getAttribute('data-nav-chapter') === id;
      link.classList.toggle('active', isActive);
      if (isActive) {
        link.setAttribute('aria-current', 'page');
      } else {
        link.removeAttribute('aria-current');
      }
    });

    if (prevBtn && prevTitleEl) {
      if (idx > 0) {
        prevBtn.disabled = false;
        prevTitleEl.textContent = chapters[idx - 1].getAttribute('data-chapter-title') || '';
        prevBtn.setAttribute('data-target', chapterIds[idx - 1]);
      } else {
        prevBtn.disabled = true;
        prevTitleEl.textContent = '';
        prevBtn.removeAttribute('data-target');
      }
    }
    if (nextBtn && nextTitleEl) {
      if (idx < chapters.length - 1) {
        nextBtn.disabled = false;
        nextTitleEl.textContent = chapters[idx + 1].getAttribute('data-chapter-title') || '';
        nextBtn.setAttribute('data-target', chapterIds[idx + 1]);
      } else {
        nextBtn.disabled = true;
        nextTitleEl.textContent = '';
        nextBtn.removeAttribute('data-target');
      }
    }

    if (updateHash) {
      try {
        history.replaceState(null, '', '#' + (scrollTargetId || id));
      } catch (_) {}
    }

    if (scrollTargetId) {
      const targetEl = document.getElementById(scrollTargetId);
      if (targetEl) {
        targetEl.scrollIntoView({ behavior: 'smooth', block: 'start' });
        return;
      }
    }

    if (root.getAttribute('data-view') === 'book') {
      window.scrollTo({ top: 0, behavior: 'smooth' });
    } else {
      chapters[idx].scrollIntoView({ behavior: 'smooth', block: 'start' });
    }
  }

  document.querySelectorAll('[data-nav-chapter]').forEach((link) => {
    link.addEventListener('click', (e) => {
      e.preventDefault();
      const chId = link.getAttribute('data-nav-chapter');
      const href = link.getAttribute('href') || '';
      const anchorId = href.startsWith('#') ? href.slice(1) : chId;
      activateChapter(chId, anchorId === chId ? null : anchorId, true);
      if (isMobile()) setSidebar('collapsed', false);
    });
  });

  [prevBtn, nextBtn].forEach((btn) => {
    if (!btn) return;
    btn.addEventListener('click', () => {
      const target = btn.getAttribute('data-target');
      if (target) activateChapter(target, null, true);
    });
  });

  // Keyboard shortcuts: '[' toggles sidebar, Left/Right arrows page chapters in book view.
  document.addEventListener('keydown', (e) => {
    if (isEditableTarget(e.target) || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === '[') {
      const next = root.getAttribute('data-sidebar') === 'open' ? 'collapsed' : 'open';
      setSidebar(next, true);
      return;
    }
    if (root.getAttribute('data-view') === 'book') {
      const idx = chapterIds.indexOf(activeId);
      if (e.key === 'ArrowLeft' && idx > 0) {
        activateChapter(chapterIds[idx - 1], null, true);
      } else if (e.key === 'ArrowRight' && idx < chapterIds.length - 1) {
        activateChapter(chapterIds[idx + 1], null, true);
      }
    }
  });

  // Deep-link initialization from URL hash.
  function initFromHash() {
    const rawHash = (window.location.hash || '').replace(/^#/, '');
    if (rawHash) {
      if (chapterIds.includes(rawHash)) {
        activateChapter(rawHash, null, false);
        return;
      }
      const target = document.getElementById(rawHash);
      const owner = target && target.closest('[data-chapter]');
      if (owner) {
        activateChapter(owner.getAttribute('data-chapter'), rawHash, false);
        return;
      }
    }
    if (chapterIds.length > 0) {
      activateChapter(chapterIds[0], null, false);
    }
  }
  initFromHash();
  window.addEventListener('hashchange', initFromHash);

  // ---------- Impact Matrix Search Filter ----------
  const impactFilter = document.getElementById('impact-filter');
  if (impactFilter) {
    impactFilter.addEventListener('input', () => {
      const q = impactFilter.value.trim().toLowerCase();
      document.querySelectorAll('[data-impact-row]').forEach((row) => {
        const text = row.textContent.toLowerCase();
        row.style.display = !q || text.includes(q) ? '' : 'none';
      });
    });
  }

  // ---------- Edge Case Status Pills ----------
  document.querySelectorAll('[data-edge-filter]').forEach((btn) => {
    btn.setAttribute('aria-pressed', btn.classList.contains('active') ? 'true' : 'false');
    btn.addEventListener('click', () => {
      document.querySelectorAll('[data-edge-filter]').forEach((b) => {
        const isCurrent = b === btn;
        b.classList.toggle('active', isCurrent);
        b.setAttribute('aria-pressed', isCurrent ? 'true' : 'false');
      });
      const status = btn.getAttribute('data-edge-filter');
      let visibleCount = 0;
      document.querySelectorAll('[data-edge-card]').forEach((card) => {
        const cardStatus = card.getAttribute('data-edge-status');
        const show = status === 'all' || cardStatus === status;
        card.style.display = show ? '' : 'none';
        if (show) visibleCount += 1;
      });
      const emptyEl = document.getElementById('edge-empty-state');
      if (emptyEl) {
        emptyEl.style.display = visibleCount === 0 ? '' : 'none';
      }
    });
  });

  // ---------- Diff Collapse Toggles & Toolbar ----------
  document.querySelectorAll('[data-diff-toggle]').forEach((btn) => {
    const card = btn.closest('.diff-file');
    if (card) {
      btn.setAttribute('aria-expanded', card.classList.contains('collapsed') ? 'false' : 'true');
    }
    btn.addEventListener('click', () => {
      const targetCard = btn.closest('.diff-file');
      if (targetCard) {
        const collapsed = targetCard.classList.toggle('collapsed');
        btn.setAttribute('aria-expanded', collapsed ? 'false' : 'true');
      }
    });
  });

  const diffFilter = document.getElementById('diff-filter');
  if (diffFilter) {
    diffFilter.addEventListener('input', () => {
      const q = diffFilter.value.trim().toLowerCase();
      document.querySelectorAll('[data-diff-file]').forEach((card) => {
        const p = (card.getAttribute('data-diff-path') || '').toLowerCase();
        card.style.display = !q || p.includes(q) ? '' : 'none';
      });
    });
  }

  const diffModeBtn = document.getElementById('diff-mode-toggle');
  if (diffModeBtn) {
    const splitLbl = diffModeBtn.getAttribute('data-label-split') || 'Split View';
    const unifiedLbl = diffModeBtn.getAttribute('data-label-unified') || 'Unified View';
    const syncDiffMode = () => {
      diffModeBtn.textContent = root.getAttribute('data-diff-mode') === 'split' ? unifiedLbl : splitLbl;
    };
    syncDiffMode();
    diffModeBtn.addEventListener('click', () => {
      const next = root.getAttribute('data-diff-mode') === 'split' ? 'unified' : 'split';
      root.setAttribute('data-diff-mode', next);
      syncDiffMode();
    });
  }

  const expandAllBtn = document.getElementById('diff-expand-all');
  if (expandAllBtn) {
    expandAllBtn.addEventListener('click', () => {
      document.querySelectorAll('[data-diff-file]').forEach((c) => {
        c.classList.remove('collapsed');
        c.querySelectorAll('[data-diff-toggle]').forEach((btn) => btn.setAttribute('aria-expanded', 'true'));
      });
    });
  }

  const collapseAllBtn = document.getElementById('diff-collapse-all');
  if (collapseAllBtn) {
    collapseAllBtn.addEventListener('click', () => {
      document.querySelectorAll('[data-diff-file]').forEach((c) => {
        c.classList.add('collapsed');
        c.querySelectorAll('[data-diff-toggle]').forEach((btn) => btn.setAttribute('aria-expanded', 'false'));
      });
    });
  }

  // ---------- Live Sign-Off Note & Copy Approval Command ----------
  const copyBtn = document.getElementById('copy-approve');
  const cmdEl = document.getElementById('approve-cmd-text');
  const noteInput = document.getElementById('approve-note');
  if (noteInput && cmdEl) {
    const base = cmdEl.getAttribute('data-base-cmd') || cmdEl.textContent.trim();
    noteInput.addEventListener('input', () => {
      const raw = noteInput.value.trim();
      if (!raw) {
        cmdEl.textContent = base;
      } else {
        const escaped = raw.replace(/\\/g, '\\\\').replace(/"/g, '\\"');
        cmdEl.textContent = base + ' --note "' + escaped + '"';
      }
    });
  }
  if (copyBtn && cmdEl) {
    const origCopyLbl = copyBtn.getAttribute('data-label-copy-cmd') || copyBtn.textContent.trim();
    const copiedLbl = copyBtn.getAttribute('data-label-copied') || 'Copied!';
    copyBtn.addEventListener('click', async () => {
      const text = cmdEl.textContent.trim();
      try {
        await navigator.clipboard.writeText(text);
        copyBtn.textContent = copiedLbl;
      } catch (_) {
        const ta = document.createElement('textarea');
        ta.value = text;
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        document.body.removeChild(ta);
        copyBtn.textContent = copiedLbl;
      }
      setTimeout(() => { copyBtn.textContent = origCopyLbl; }, 1500);
    });
  }

  // ---------- Print / Export PDF ----------
  const printBtn = document.getElementById('print-btn');
  if (printBtn) {
    printBtn.addEventListener('click', () => window.print());
  }

  // ---------- Auto Copy Button on Code Blocks ----------
  const codeCopyLbl = root.getAttribute('data-label-copy') || 'Copy';
  const codeCopiedLbl = root.getAttribute('data-label-copied') || 'Copied!';
  document.querySelectorAll('pre.code-block').forEach((pre) => {
    const parent = pre.parentNode;
    if (!parent || parent.classList?.contains('code-wrap')) return;
    const wrap = document.createElement('div');
    wrap.className = 'code-wrap';
    parent.insertBefore(wrap, pre);
    wrap.appendChild(pre);
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'code-copy-btn';
    btn.textContent = codeCopyLbl;
    btn.addEventListener('click', async () => {
      const txt = pre.textContent || '';
      try {
        await navigator.clipboard.writeText(txt);
        btn.textContent = codeCopiedLbl;
      } catch (_) {
        const ta = document.createElement('textarea');
        ta.value = txt;
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        document.body.removeChild(ta);
        btn.textContent = codeCopiedLbl;
      }
      setTimeout(() => { btn.textContent = codeCopyLbl; }, 1400);
    });
    wrap.appendChild(btn);
  });

  // ---------- Persistent Review Checklist ----------
  const checkContainer = document.getElementById('review-checklist');
  if (checkContainer) {
    const key = 'jujilin-check-' + (checkContainer.getAttribute('data-run-key') || 'default');
    let state = {};
    try { state = JSON.parse(localStorage.getItem(key) || '{}'); } catch (_) {}
    checkContainer.querySelectorAll('input[type="checkbox"]').forEach((box, idx) => {
      const id = 'item-' + idx;
      if (state[id]) box.checked = true;
      box.addEventListener('change', () => {
        state[id] = box.checked;
        try { localStorage.setItem(key, JSON.stringify(state)); } catch (_) {}
      });
    });
  }

  // ---------- Interactive Blast-Radius SVG Graph ----------
  const graphRoot = document.getElementById('blast-graph');
  if (graphRoot) {
    const viewport = document.getElementById('blast-graph-viewport');
    const inspector = document.getElementById('blast-graph-inspector');
    let zoom = 1;
    const applyZoom = () => {
      if (viewport) {
        viewport.setAttribute('transform', 'translate(' + (450 * (1 - zoom)) + ' ' + (210 * (1 - zoom)) + ') scale(' + zoom + ')');
      }
    };
    const zIn = document.getElementById('graph-zoom-in');
    const zOut = document.getElementById('graph-zoom-out');
    const zReset = document.getElementById('graph-zoom-reset');
    if (zIn) zIn.addEventListener('click', () => { zoom = Math.min(2.2, zoom + 0.2); applyZoom(); });
    if (zOut) zOut.addEventListener('click', () => { zoom = Math.max(0.6, zoom - 0.2); applyZoom(); });
    if (zReset) zReset.addEventListener('click', () => { zoom = 1; applyZoom(); });

    const selectNode = (node) => {
      const id = node.getAttribute('data-node-id') || '';
      graphRoot.querySelectorAll('.graph-node').forEach((n) => n.classList.toggle('selected', n === node));
      graphRoot.querySelectorAll('.graph-edge').forEach((edge) => {
        const connected = edge.getAttribute('data-edge-from') === id || edge.getAttribute('data-edge-to') === id;
        edge.classList.toggle('highlighted', connected);
        edge.classList.toggle('dimmed', !connected);
      });
      if (inspector) {
        const lbl = node.getAttribute('data-node-label') || id;
        const meta = node.getAttribute('data-node-meta') || '';
        inspector.textContent = meta ? (lbl + ' — ' + meta) : lbl;
        inspector.classList.remove('muted');
      }
    };

    graphRoot.querySelectorAll('.graph-node').forEach((node) => {
      node.addEventListener('click', () => selectNode(node));
      node.addEventListener('keydown', (e) => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          selectNode(node);
        }
      });
    });
  }
})();
