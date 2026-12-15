// Measure only local documents, after load. Avoid mutating the page, disabling
// scroll, or shrinking long documents into an unreadable thumbnail.
(() => {
  const root = document.scrollingElement || document.documentElement;
  const width = Math.max(root.scrollWidth, document.body?.scrollWidth || 0);
  const height = Math.max(root.scrollHeight, document.body?.scrollHeight || 0);
  if (width <= innerWidth + 1 && height <= innerHeight + 1) return 1;
  return Math.max(0.4, Math.min(innerWidth / width, innerHeight / height) * 0.99);
})()
