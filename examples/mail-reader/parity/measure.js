// Evaluate this function in the displayed message document, outside the email itself.
function measureReceipt(doc) {
    const view = doc.defaultView;
    const style = node => view.getComputedStyle(node);
    const box = node => {
        if (!node) return null;
        const { x, y, width, height } = node.getBoundingClientRect();
        return [x, y, width, height].map(value => Math.round(value * 10) / 10);
    };
    const table = [...doc.querySelectorAll("table")].find(node =>
        node.textContent.includes("Workshop") && node.querySelector("td[rowspan]")
    );
    if (!table) return { found: false, viewport: view.innerWidth };
    const [header, workshop, lower, total] = table.rows;
    const title = header.cells[0].querySelector(".title");
    const wide = header.cells[0].querySelector(".wide");
    const narrow = header.cells[0].querySelector(".narrow");
    const pre = doc.querySelector("blockquote pre");
    const local = [...doc.images].find(image => image.alt === "Local status mark");
    const remote = [...doc.images].find(image => image.alt === "Remote banner");
    const imageSize = image => image ? [image.naturalWidth, image.naturalHeight] : null;
    const nodes = doc.createTreeWalker(doc.body, 4); // NodeFilter.SHOW_TEXT
    let text = nodes.nextNode();
    while (text && !text.textContent.includes("Remote banner")) text = nodes.nextNode();
    const placeholder = text?.parentElement;
    const altBounds = placeholder?.getBoundingClientRect();
    return {
        found: true,
        viewport: view.innerWidth,
        table: box(table),
        headingColSpan: header.cells[0].colSpan,
        itemRowSpan: workshop.cells[0].rowSpan,
        amounts: [workshop.cells[1], lower.cells[0], total.cells[1]].map(node => node.textContent.trim()),
        amountEdges: [workshop.cells[1], lower.cells[0], total.cells[1]].map(node => box(node)[0] + box(node)[2]),
        amountAlign: style(total.cells[1]).textAlign,
        titleSize: title && style(title).fontSize,
        titleWeight: title && style(title).fontWeight,
        titleColor: title && style(title).color,
        wideHeight: box(wide)?.[3],
        narrowHeight: box(narrow)?.[3],
        code: pre?.textContent,
        codeStyle: pre && [style(pre).whiteSpace, style(pre).fontFamily],
        localImage: imageSize(local),
        remoteImage: imageSize(remote),
        remoteAlternative: !!remote || !!text,
        remoteTextVisible: !!altBounds && altBounds.width > 0 && altBounds.height > 0 &&
            style(placeholder).visibility === "visible"
    };
}
