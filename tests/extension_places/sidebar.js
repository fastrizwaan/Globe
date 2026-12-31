const say = text => browser.runtime.sendMessage(text);
say("sidebar opened");
document.getElementById("text").oninput = event => say("sidebar typed " + event.target.value);
let last = 0;
addEventListener("resize", () => { clearTimeout(last); last = setTimeout(() => say("sidebar width " + innerWidth), 300); });
