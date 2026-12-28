// Checks how the meter ranks players per metric (overlay/DpsMeter.qml) by
// running its functions: node scripts/test-meter-ranking.js
const src = require("fs").readFileSync(__dirname + "/../overlay/DpsMeter.qml", "utf8");
const fn = (name) => src.match(new RegExp(`    function ${name}\\([^]*?\\}\\n(?=\\n|    [a-z/])`))[0];
const { amount, rankBy } = new Function(`${["amount", "rankBy"].map(fn).join("\n")}
  return { amount, rankBy };`)();

const eq = (got, want, what) => {
    if (JSON.stringify(got) !== JSON.stringify(want)) {
        console.error(`FAIL ${what}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
        process.exitCode = 1;
    }
};
// As the daemon sends them: by damage, the healer who dealt none last.
const players = [
    { id: 1, damage: 900, heal: 50 },
    { id: 2, damage: 500, heal: 0 },
    { id: 4, damage: 100, heal: 300 },
    { id: 3, damage: 0, heal: 300 },
];
const ids = (metric) => rankBy(players, metric).map((p) => p.id);
for (const metric of ["damage", "dps", "both"]) eq(ids(metric), [1, 2, 4, 3], `${metric} keeps the daemon's order`);
eq(ids("hps"), [3, 4, 1], "HPS ranks by healing, without those who didn't heal");
eq(players.map((p) => p.id), [1, 2, 4, 3], "ranking leaves the state alone");
eq([amount(players[0], "hps"), amount(players[0], "dps")], [50, 900], "the bar follows the metric");
eq(rankBy([{ id: 1, damage: 5 }], "hps"), [], "an older daemon sends no healing");
if (!process.exitCode) console.log("meter ranking: ok");
