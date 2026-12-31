// Everything is told to the server of the page that was open first, which prints it.
let base;
const ready = browser.tabs.query({}).then(async function find(tabs) {
    const tab = tabs.find(tab => tab.url.startsWith("http"));
    if (!tab) {
        await new Promise(done => setTimeout(done, 300));
        return find(await browser.tabs.query({}));
    }
    base = new URL(tab.url).origin;
});
const say = async text => { await ready; await fetch(base + "/log?" + encodeURIComponent("places " + text)); };
const wait = time => new Promise(done => setTimeout(done, time));
const path = url => url.startsWith("http") ? new URL(url).pathname.slice(1) : url;
browser.runtime.onMessage.addListener(say);
browser.history.onVisited.addListener(page => say("visited " + path(page.url)));
browser.history.onVisitRemoved.addListener(gone => say("removed " + (gone.allHistory ? "all" : gone.urls.map(path).sort().join(" "))));
browser.sessions.onChanged.addListener(() => say("closed tabs changed"));

const tell = async (name, run) => {
    try { await say(name + ": " + await run()); } catch (error) { await say(name + " failed: " + error.message); }
};
const found = async query => (await browser.history.search(query)).map(page => path(page.url) + " " + page.visitCount).join(", ") || "nothing";
browser.commands.onCommand.addListener(async name => {
    if (name === "history")
        return tell("history", () => found({ text: "", startTime: 0 }));
    const tree = node => node.type === "folder" ? node.title + "(" + node.children.map(tree).join(" ") + ")" : node.title;
    await tell("bookmarks", async () => tree((await browser.bookmarks.getTree())[0]));
    await tell("bookmark", async () => (await browser.bookmarks.search("Second")).map(found => path(found.url)).join(" "));
    await tell("idle", () => browser.idle.queryState(15));
    let tab;
    await tell("opened", async () => { tab = await browser.tabs.create({ url: base + "/second.html" }); await wait(1500); return path((await browser.tabs.get(tab.id)).url); });
    await tell("found", () => found({ text: "SECOND html", startTime: 0 }));
    await tell("found later", () => found({ text: "", startTime: Date.now() + 60000 }));
    await tell("found at most", () => found({ text: "", startTime: 0, maxResults: 1 }));
    await browser.tabs.remove(tab.id);
    await wait(700);
    await tell("closed", async () => (await browser.sessions.getRecentlyClosed()).map(closed => path(closed.tab.url) + " " + (Math.abs(Date.now() - closed.lastModified) < 60000)).join(", "));
    await tell("restored", async () => path((await browser.sessions.restore()).tab.url || "a tab"));
    await wait(1000);
    await tell("tabs", async () => (await browser.tabs.query({})).map(tab => path(tab.url)).join(" "));
    await tell("closed after", async () => (await browser.sessions.getRecentlyClosed()).length);
    await tell("restored none", () => browser.sessions.restore("none"));
});
