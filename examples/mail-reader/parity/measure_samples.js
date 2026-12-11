// Run against the selected email body in its own document.
function measureNewsletter(doc) {
    const sheet = doc.querySelector("table.sheet");
    const hero = doc.querySelector("td.hero");
    if (!sheet || !hero) return {found: false};
    const view = doc.defaultView;
    const style = node => view.getComputedStyle(node);
    const stats = [...doc.querySelectorAll("table.counts .count")];
    const bars = [...doc.querySelectorAll("table.stations .track")];
    return {
        found: true, viewport: view.innerWidth,
        title: hero.querySelector("h1").textContent,
        gradient: style(hero).backgroundImage.includes("linear-gradient("),
        heroPadding: style(hero).paddingLeft,
        counters: stats.map(node => node.textContent),
        counterSize: style(stats[0]).fontSize,
        countOnSameRow: Math.abs(stats[0].getBoundingClientRect().top - stats[1].getBoundingClientRect().top) < 1,
        stations: [...doc.querySelectorAll("table.stations tr")].map(row =>
            [row.cells[0].textContent.trim(), row.cells[2].textContent.trim()]),
        barPercentages: bars.map(track => Math.round(
            track.querySelector(".bar").getBoundingClientRect().width * 100 / track.getBoundingClientRect().width)),
        tableWidth: Math.round(sheet.getBoundingClientRect().width * 10) / 10,
        reportLabel: [...doc.querySelectorAll("a")].some(link => link.textContent === "阅读完整观测记录"),
        reportNavigable: [...doc.links].some(link => link.textContent === "阅读完整观测记录")
    };
}

function measureReview(doc) {
    const pre = [...doc.querySelectorAll("pre")].find(node => node.textContent.includes("SELECT subject"));
    if (!pre) return {found: false};
    const view = doc.defaultView;
    const quote = [...doc.querySelectorAll("blockquote blockquote")].find(node =>
        node.textContent.includes("最初的样本里只有三字以上的查询。"));
    const outer = quote?.parentElement.closest("blockquote");
    const image = [...doc.images].find(node => node.alt === "项目组签名图片");
    return {
        found: true, viewport: view.innerWidth,
        sql: pre.textContent,
        whiteSpace: view.getComputedStyle(pre).whiteSpace,
        heading: [...doc.querySelectorAll("h2")].some(node => node.textContent === "已验证短词搜索"),
        nestedQuote: !!outer && outer.textContent.includes("通过中文正文找到这两封邮件"),
        quoteInsets: outer && [outer, quote].map(node => Math.round(node.getBoundingClientRect().left)),
        externalDecoded: !!image && image.naturalWidth > 0,
        signatureAlternative: !!image || doc.body.textContent.includes("项目组签名图片")
    };
}
