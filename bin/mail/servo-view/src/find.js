// Runs in the inert message's own WebView, with arguments encoded as JSON by the host.
(query, ordinal) => {
    const selection = window.getSelection();
    const previous = window.__gdsMailFind;
    if (!query) {
        if (previous?.range && selection.rangeCount && selection.getRangeAt(0) === previous.range) {
            selection.removeAllRanges();
        }
        window.__gdsMailFind = undefined;
        return [0, 0];
    }
    let state = previous;
    if (state?.query !== query) {
        const needle = query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
        const expression = new RegExp(needle, 'giu');
        const groups = [];
        let total = 0;
        let parts = [], length = 0;
        function finish() {
            if (length) {
                const text = parts.map(p => p.node.data).join('');
                let count = 0;
                for (const _ of text.matchAll(expression)) count++;
                if (count) {
                    groups.push({text, parts, start: total, count});
                    total += count;
                }
            }
            parts = []; length = 0;
        }
        function visit(node) {
            if (node.nodeType === Node.TEXT_NODE) {
                if (node.length) {
                    parts.push({node, start: length});
                    length += node.length;
                }
                return;
            }
            if (node.nodeType !== Node.ELEMENT_NODE || /^(STYLE|SCRIPT|TEMPLATE)$/.test(node.tagName)) return;
            const style = getComputedStyle(node);
            if (style.display === 'none' || style.visibility !== 'visible') return;
            const boundary = node.tagName === 'BR' || !(style.display === 'contents' || style.display.startsWith('inline'));
            if (boundary) finish();
            for (const child of node.childNodes) visit(child);
            if (boundary) finish();
        }
        visit(document.body);
        finish();
        state = window.__gdsMailFind = {query, groups, total, expression};
    }
    const total = state.total;
    if (!total) {
        if (previous?.range && selection.rangeCount && selection.getRangeAt(0) === previous.range) selection.removeAllRanges();
        return [0, 0];
    }
    const index = ((ordinal % total) + total) % total;
    const {parts, text, start} = state.groups.find(group => index < group.start + group.count);
    let position = start, from, to;
    for (const match of text.matchAll(state.expression)) {
        if (position++ === index) { from = match.index; to = from + match[0].length; break; }
    }
    function containing(offset) {
        let low = 0, high = parts.length;
        while (low + 1 < high) {
            const mid = (low + high) >>> 1;
            if (parts[mid].start <= offset) low = mid;
            else high = mid;
        }
        return parts[low];
    }
    const a = containing(from), b = containing(to - 1);
    const range = document.createRange();
    range.setStart(a.node, from - a.start);
    range.setEnd(b.node, to - b.start);
    selection.removeAllRanges();
    selection.addRange(range);
    state.range = range;
    const rect = range.getBoundingClientRect();
    if (rect.top < 0 || rect.bottom > innerHeight || rect.left < 0 || rect.right > innerWidth) {
        window.scrollBy(rect.left < 0 || rect.right > innerWidth ? rect.left - innerWidth / 3 : 0,
                        rect.top - innerHeight / 3);
    }
    return [index + 1, total];
}
