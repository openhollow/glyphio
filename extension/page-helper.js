// The page side of a full-page capture: finds what scrolls, moves it to exact positions, and
// tidies the page for the camera. One copy, used two ways:
//   * the browser extension injects this file into the tab (capture.js calls it);
//   * the app embeds it for browsers it scripts directly (src-tauri/src/capture/scroll/page.rs).
// It installs `window.__glyphio` once and removes it, and every change it made, in `restore`.
// Written as an expression with no dependencies because both callers inject it as text.
(function () {
  if (window.__glyphio) return;
  var g = window.__glyphio = { touched: [], el: null, start: 0 };

  var isDocument = function (e) {
    return e === document.scrollingElement || e === document.documentElement || e === document.body;
  };
  var scrollable = function (e) {
    if (!e || e.nodeType !== 1) return false;
    var o = getComputedStyle(e).overflowY;
    return (o === 'auto' || o === 'scroll' || o === 'overlay') && e.scrollHeight > e.clientHeight + 1;
  };
  // The document when it scrolls; otherwise the panel under the middle of the window, which is
  // what web apps that pin the document scroll instead.
  g.scroller = function () {
    var root = document.scrollingElement || document.documentElement;
    if (root.scrollHeight > root.clientHeight + 1 && getComputedStyle(root).overflowY !== 'hidden'
        && (!document.body || getComputedStyle(document.body).overflowY !== 'hidden')) return root;
    var e = document.elementFromPoint(innerWidth / 2, innerHeight / 2);
    while (e && !isDocument(e)) { if (scrollable(e)) return e; e = e.parentElement; }
    return root;
  };

  // Every element, including those inside open shadow roots.
  var each = function (root, visit) {
    var all = root.querySelectorAll('*');
    for (var i = 0; i < all.length; i++) {
      visit(all[i]);
      if (all[i].shadowRoot) each(all[i].shadowRoot, visit);
    }
  };
  var set = function (e, rules) {
    if (!g.touched.some(function (t) { return t[0] === e; })) g.touched.push([e, e.getAttribute('style')]);
    for (var prop in rules) e.style.setProperty(prop, rules[prop], 'important');
  };

  g.state = function () {
    var e = g.el, pending = 0, imgs = document.images;
    for (var i = 0; i < imgs.length && i < 5000; i++) {
      if (imgs[i].complete) continue;
      var r = imgs[i].getBoundingClientRect();
      if (r.bottom > 0 && r.top < innerHeight && r.width > 0) pending++;
    }
    // Where the scrolling content shows in the window, in CSS px, without its scroll bars.
    var box = { x: 0, y: 0 };
    if (!isDocument(e)) {
      var b = e.getBoundingClientRect();
      box = { x: b.left + e.clientLeft, y: b.top + e.clientTop };
    }
    return {
      y: e.scrollTop, extent: e.scrollHeight, viewport: e.clientHeight,
      inner: innerHeight, innerWidth: innerWidth, pending: pending,
      region: { x: box.x, y: box.y, w: e.clientWidth, h: e.clientHeight }
    };
  };

  g.prepare = function () {
    g.el = g.scroller();
    g.start = g.el.scrollTop;
    // Smooth scrolling and snapping would leave the page somewhere other than where it was
    // sent; anchoring would shift it as images load; an overlay scroll bar would be in shot.
    var still = { 'scroll-behavior': 'auto', 'scroll-snap-type': 'none', 'overflow-anchor': 'none' };
    if (g.el.clientWidth === g.el.offsetWidth || (isDocument(g.el) && g.el.clientWidth === innerWidth)) {
      still['scrollbar-width'] = 'none';
    }
    set(document.documentElement, still);
    if (g.el !== document.documentElement) set(g.el, still);
    g.el.scrollTop = 0;
    return g.state();
  };

  // Let sticky elements into the flow, so each shows once, in its place; hide fixed ones, which
  // would repeat in every frame. With `all` false a header across the top is left for the first
  // frame. Called again after each scroll: many headers only become fixed once you scroll.
  g.pin = function (all) {
    each(document.body || document.documentElement, function (e) {
      if (e.__glyphio) return;
      var p = getComputedStyle(e).position;
      if ((p !== 'fixed' && p !== 'sticky') || e.contains(g.el)) return;
      if (p === 'sticky') {
        // Relative, not static: absolutely placed children keep their anchor. The offsets
        // meant for sticking would shift it, so they go.
        set(e, { position: 'relative', top: 'auto', bottom: 'auto', left: 'auto', right: 'auto', transition: 'none' });
        e.__glyphio = 1;
        return;
      }
      var r = e.getBoundingClientRect();
      if (!all && r.top <= 1 && r.bottom > 0 && r.height < innerHeight / 3 && r.width > innerWidth / 2) return;
      set(e, { visibility: 'hidden', transition: 'none', animation: 'none' });
      // `visibility` can be switched back on by a child; `opacity` cannot.
      e.style.setProperty('opacity', '0', 'important');
      e.__glyphio = 1;
    });
    g.tidied = all;
    return g.state();
  };

  g.to = function (y) {
    g.el.scrollTop = y;
    if (g.tidied) g.pin(true);
    return g.state();
  };

  g.restore = function () {
    for (var i = g.touched.length - 1; i >= 0; i--) {
      var e = g.touched[i][0], style = g.touched[i][1];
      if (style === null) e.removeAttribute('style'); else e.setAttribute('style', style);
      delete e.__glyphio;
    }
    // Back to where the reader was, at once even on a page that scrolls smoothly.
    if (g.el) g.el.scrollTo({ top: g.start, behavior: 'instant' });
    delete window.__glyphio;
    return { y: 0, extent: 0, viewport: 0, inner: 0, pending: 0 };
  };
})();
