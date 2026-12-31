// Checks overlay/PartyFrames.qml's texts and Settings.qml's off-by-default widgets.
const fs = require("fs");
const read = (file) => fs.readFileSync(`${__dirname}/../overlay/${file}`, "utf8");
const fn = (src, name) => src.match(new RegExp(`    function ${name}\\([^]*?\\n    }\\n`))[0];
const eq = (got, want, what) => {
    if (JSON.stringify(got) !== JSON.stringify(want)) {
        console.error(`FAIL ${what}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
        process.exitCode = 1;
    }
};

const qml = read("PartyFrames.qml");
const names = ["fraction", "hpText", "timeLeft", "plainIcon"];
const { fraction, hpText, timeLeft, plainIcon } = new Function(
    `const Theme = { compact: String };\n${names.map((n) => fn(qml, n)).join("")}return { ${names} };`)();
const member = (hp, maxHp, more) => ({ hp, maxHp, dead: false, maxIsApproximate: false, ...more });
eq(hpText(member(500, 1000)), "500  50%", "HP with its percent");
eq(hpText(member(500, 1000, { maxIsApproximate: true })), "500  ~50%", "your max is a guess");
eq([hpText(member(-1, 0)), fraction(member(-1, 0))], ["HP unknown", 0], "unknown HP");
eq([hpText(member(500, 0)), fraction(member(500, 0))], ["500", 0], "HP without a max has no percent");
eq(hpText(member(0, 1000, { dead: true })), "dead", "dead");
eq([timeLeft(null, 0), timeLeft(900, 1000), timeLeft(12_400, 0), timeLeft(125_000, 0)], ["", "", "13", "2m"], "time left");
eq(plainIcon("x/ICON_CL_SKILL_040_Buff.png"), "x/ICON_CL_SKILL_040.png", "an icon variant falls back to the skill's");
eq(plainIcon("x/ICON_CL_SKILL_041.png"), "x/ICON_CL_SKILL_041.png", "a skill's icon stays");

const src = read("Settings.qml");
const settings = { adapter: { widgets: {}, layouts: [] }, get widgets() { return this.adapter.widgets; } };
settings.offByDefault = JSON.parse(src.match(/property var offByDefault: (.*)/)[1]);
const own = ["widgetVisible", "updateWidget", "setWidgetPos", "setWidgetVisible", "saveLayout", "loadLayout", "resetLayout"];
const s = new Function("settings", `with (settings) {\n${own.map((n) => fnOrLine(n)).join("")}return { ${own} };}`)(settings);
function fnOrLine(name) {
    const oneLine = src.match(new RegExp(`    function ${name}\\(.*}\\n`));
    return oneLine ? oneLine[0] : fn(src, name);
}
eq([s.widgetVisible("partyFrames"), s.widgetVisible("meter")], [false, true], "only party frames start off");
s.setWidgetPos("partyFrames", 1, 2);
eq(s.widgetVisible("partyFrames"), false, "moving it doesn't turn it on");
s.saveLayout(0);
s.setWidgetVisible("partyFrames", true);
s.setWidgetVisible("meter", false);
s.saveLayout(1);
s.resetLayout();
eq(settings.adapter.widgets, { partyFrames: { visible: true }, meter: { visible: false } }, "a reset keeps what's shown");
s.loadLayout(0);
eq([s.widgetVisible("partyFrames"), s.widgetVisible("meter")], [false, true], "a layout from before");
s.loadLayout(1);
eq([s.widgetVisible("partyFrames"), s.widgetVisible("meter")], [true, false], "a layout with it on");
if (!process.exitCode) console.log("party frames: ok");
