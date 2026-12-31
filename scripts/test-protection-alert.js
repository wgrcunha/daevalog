// Checks overlay/ProtectionAlert.qml: closing it, its chime and its test.
const fs = require("fs");
const src = fs.readFileSync(__dirname + "/../overlay/ProtectionAlert.qml", "utf8");
const fn = (name) => src.match(new RegExp(`    function ${name}\\([^]*?\\n    }\\n`))[0];
const line = (start) => src.match(new RegExp(`${start}(.*)`))[1];
const played = [];
const alert = {
    missing: false, buffOn: false, dismissed: false, testing: false,
    settings: { notifyProtection: true, protectionSound: false },
    testTimer: { restart() {} },
    Quickshell: { execDetached: (cmd) => played.push(cmd), shellDir: "/x" },
};
const run = new Function("alert", `with (alert) {
    ${fn("test")}\n${fn("close")}\n${fn("chime")}
    const isDue = () => ${line("readonly property bool due: ")};
    return {
        test, close, isDue,
        isActive: () => { const due = isDue(); return ${line("readonly property bool active: ")}; },
        buffOnChanged: () => { ${line("onBuffOnChanged: ")} },
        dueChanged: () => { const due = isDue(); ${line("onDueChanged: ")} },
    };
}`)(alert);
const eq = (got, want, what) => {
    if (JSON.stringify(got) !== JSON.stringify(want)) {
        console.error(`FAIL ${what}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
        process.exitCode = 1;
    }
};
// What the bindings do when the daemon speaks.
const say = (missing, on = false) => {
    const before = run.isDue();
    alert.missing = missing;
    alert.buffOn = on;
    run.buffOnChanged();
    if (run.isDue() !== before) run.dueChanged();
};

eq(run.isActive(), false, "nothing said yet");
say(true);
eq(run.isActive(), true, "the buff is off");
eq(played.length, 0, "silent by default");
run.close();
eq(run.isActive(), false, "closed");
say(false);
say(true);
eq(run.isActive(), false, "still off in the next fight: stays closed");
say(false, true);
alert.settings.protectionSound = true;
say(true);
eq(run.isActive(), true, "back on, then off again: a new alert");
eq(played.length, 1, "the chime plays once");
alert.settings.notifyProtection = false;
eq(run.isActive(), false, "turned off");
run.test();
eq(run.isActive(), true, "a test shows even turned off");
alert.missing = false;
run.close();
eq([run.isActive(), alert.dismissed], [false, false], "closing a test hides no later alert");
if (!process.exitCode) console.log("protection alert: ok");
