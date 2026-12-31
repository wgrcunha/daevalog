#!/usr/bin/env python3
"""A stand-in for aion2-meterd that serves a made-up fight, for working on the
overlay without the game: python3 scripts/mock-daemon.py [socket-path]"""

import json
import math
import os
import random
import socket
import sys
import threading
import time

ICON_BASE = "https://assets.playnccdn.com/static-aion2-gamedata/resources"
PATH = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), "aion2-meter.sock")

PLAYERS = [
    (101, "Asmo", "SORCERER", "Sorcerer", 1.00),
    (102, "Valiant", "GLADIATOR", "Gladiator", 0.92),
    (103, "Kaisinel", "ASSASSIN", "Assassin", 0.88),
    (104, "Lumiel", "RANGER", "Ranger", 0.80),
    (105, "Yustiel", "CHANTER", "Chanter", 0.45),
    (106, "Ariel", "CLERIC", "Cleric", 0.22),
    (107, "Marchutan", "CLERIC", "Cleric", 0),
]
# Healing per second; Marchutan only heals.
HPS = {101: 600, 105: 9_000, 106: 21_000, 107: 26_000}
SKILLS = ["Flame Bolt", "Ice Chain", "Blaze", "Wind Spear", "Inferno", "Frost Nova", "Summon Fire Spirit", "Erosion", "Delayed Blast", "Arcane Thunderbolt"]
LOCAL = 101
clients = []
lock = threading.Lock()
focus = {"id": None}
start = time.time()
MAX_HP = 48_000_000
history = []
# Pet levels and souls (daemon/src/pets.rs): two pets farmed in turn, a soul every 4 s.
pets = {"levels": {"1002": 1, "1003": 3, "1004": 2}, "points": {"1002": 3, "1004": 40}, "estimated": [1004], "farming": [],
        "genus": {"cogni": {"level": 5, "exp": 4550}, "fera": {"level": 6, "exp": 5000}, "natura": {"level": 5, "exp": 9450},
                  "varian": {"level": 5, "exp": 6450}, "special": {"level": 1, "exp": 200}}}
NEEDED = [5, 25, 75]


def pets_msg():
    return {"type": "pets", "server": 1001, **pets}


def farm():
    for n in iter(int, 1):
        time.sleep(4)
        now = int(time.time() * 1000)
        pet = 1002 if n % 3 else 1004
        key = str(pet)
        level, points = pets["levels"].get(key, 0), pets["points"].get(key, 0) + 1
        while level < len(NEEDED) and points >= NEEDED[level]:
            points -= NEEDED[level]
            level += 1
        pets["levels"][key], pets["points"][key] = level, points
        f = next((f for f in pets["farming"] if f["pet"] == pet), {"pet": pet, "startedMs": now, "gained": 0})
        rest = [x for x in pets["farming"] if x["pet"] != pet]
        pets["farming"] = [{**f, "lastMs": now, "gained": f["gained"] + 1}] + rest[:4]
        send_all(pets_msg())


def state():
    t = time.time() - start
    elapsed_ms = int(t * 1000)
    players, total, total_heal = [], 0, 0
    for pid, name, key, job, mult in PLAYERS:
        dps = 41_000 * mult * (1 + 0.08 * math.sin(t / 3 + pid))
        dmg = dps * max(t, 1)
        total += dmg
        hps = HPS.get(pid, 0) * (1 + 0.08 * math.sin(t / 2 + pid))
        heal = int(hps * max(t, 1))
        total_heal += heal
        players.append({"id": pid, "name": name, "job": job, "jobKey": key, "dps": dps, "damage": dmg,
                        "share": 0, "heal": heal, "hps": hps, "healShare": 0,
                        "critRate": 0.35 + 0.1 * math.sin(pid) if mult else 0, "isLocal": pid == LOCAL,
                        "combatPower": 78_000 + pid * 10})
    for p in players:
        p["share"] = p["damage"] / total * 100
        p["healShare"] = p["heal"] / total_heal * 100 if total_heal else 0
    players.sort(key=lambda p: -p["damage"])
    who = focus["id"] or LOCAL
    me = next(p for p in players if p["id"] == who)
    weights = [1 / (i + 1.3) for i in range(len(SKILLS))]
    wsum = sum(weights)
    skills = [{"code": 1000 + i, "name": n, "damage": int(me["damage"] * w / wsum), "hits": int(t * w * 3) + 1,
               "share": w / wsum, "dps": me["dps"] * w / wsum, "critRate": 0.3 + (i % 3) * 0.1,
               "backRate": 0.15 * (i % 2), "isDot": n == "Erosion",
               # The first row stands in for a basic attack, which has no icon.
               "icon": f"{ICON_BASE}/ICON_TE_SKILL_{i + 2:03}.png" if i else None} for i, (n, w) in enumerate(zip(SKILLS, weights))]
    hp = max(0, MAX_HP - total)
    return {"type": "state",
            "capture": {"gameRunning": True, "locked": True, "error": None},
            "pingMs": int(48 + 10 * math.sin(t)), "targetMode": "bossTargets",
            "target": {"id": 9001, "name": "Guardian General Kromede", "isBoss": True, "maxHp": MAX_HP, "currentHp": int(hp), "damageTaken": int(total)},
            "battleTimeMs": elapsed_ms, "players": players, "skillsOf": who, "skills": skills,
            "faction": "elyos", "character": "Asmo"}


def protection_msg():
    """Your Light of Protection: on for 12 s, off for 8."""
    on = (time.time() - start) % 20 < 12
    return {"type": "protection", "missing": not on, "on": on}


def party_msg():
    """Party frames: you, then members short of a buff, dead, out of sight, unknown and nameless."""
    t = time.time() - start
    now = int(time.time() * 1000)

    def icon(name, seconds=None):
        left = None if seconds is None else now - int(t % seconds * 1000) + seconds * 1000
        return {"icon": f"{ICON_BASE}/{name}.png", "endMs": left}

    light = icon("ICON_CL_SKILL_041")
    # The first is a 404 on the CDN, as some of the game's icon names are.
    mine = [icon("ICON_CL_SKILL_040_Buff"), icon("ICON_CL_SKILL_009", 20), icon("ICON_CL_SKILL_047", 90)]
    members = []
    for i, (pid, name, key, job, _) in enumerate(PLAYERS):
        top = 21_000 + i * 1_300
        members.append({"id": pid, "name": name, "job": job, "jobKey": key, "isLocal": pid == LOCAL,
                        "hp": int(top * (0.7 + 0.3 * math.sin(t / 2 + i))), "maxHp": top, "maxIsApproximate": pid == LOCAL,
                        "dead": False, "away": False, "protection": "on", "protectionIcon": light, "buffs": mine[:i % 4]})
    unknown = {"protection": "unknown", "protectionIcon": None, "buffs": []}
    members[1].update(protection="off")
    members[3].update(unknown, hp=0, dead=True)
    members[4].update(protectionIcon=icon("ICON_CH_SKILL_019"))
    members[5].update(unknown, away=True)
    members[6].update(unknown, name="", job="", jobKey="", hp=-1, maxHp=0)
    return {"type": "party", "members": members}


def send_all(msg):
    line = (json.dumps(msg) + "\n").encode()
    with lock:
        for c in list(clients):
            try:
                c.sendall(line)
            except OSError:
                clients.remove(c)


def reader(conn):
    for line in conn.makefile():
        try:
            cmd = json.loads(line)
        except ValueError:
            continue
        print("command:", cmd, flush=True)
        if cmd.get("cmd") == "focus":
            focus["id"] = cmd.get("id")
        elif cmd.get("cmd") == "reset":
            global start
            start = time.time()
        elif cmd.get("cmd") == "history":
            send_all({"type": "history", "fights": history})
        elif cmd.get("cmd") == "fight":
            f = next((h for h in history if h["id"] == cmd.get("id")), None)
            if f:
                send_all({"type": "fight", "summary": f, "skills": []})


def main():
    for i in range(24):
        luck = [random.uniform(0.8, 1.2) for _ in PLAYERS]
        players = [{"id": pid, "name": n, "job": j, "jobKey": k, "damage": int(9e6 * m * l), "dps": 40_000 * m * l,
                    "critRate": random.uniform(0.2, 0.4), "backRate": random.uniform(0.05, 0.3), "active": random.uniform(0.6, 0.98),
                    "heal": int(3e5 * l) if k in ("CLERIC", "CHANTER") else 0, "damageTaken": int(2e5 * l),
                    "deaths": random.choice([0, 0, 0, 1]), "gearScore": 1600 + pid, "combatPower": 78_000 + pid * 10}
                   for (pid, n, k, j, m), l in zip(PLAYERS, luck)]
        duration = 140_000 + 20_000 * (i % 4)
        for p in players:
            # Deaths bunch up around a mechanic two thirds of the way in.
            p["deathMs"] = sorted(min(duration, max(0, int(random.gauss(duration * 0.66, 15_000)))) for _ in range(p["deaths"]))
            n = -(-duration // 30_000)
            w = [random.uniform(0.6, 1.4) for _ in range(n)]
            p["damageBins"] = [int(p["damage"] * x / sum(w)) for x in w]
        history.append({"id": f"mock-{i}", "bossName": ["Kromede", "Taloc", "Padmarashka", "Beritra"][i % 4],
                        "startTimeMs": int((time.time() - 3600 * 9 * (i + 1)) * 1000), "durationMs": duration,
                        "totalDamage": sum(p["damage"] for p in players), "killed": i % 4 != 2, "players": players})
    try:
        os.unlink(PATH)
    except FileNotFoundError:
        pass
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(PATH)
    srv.listen()
    print("mock daemon on", PATH, flush=True)
    threading.Thread(target=lambda: [send_all(state()) or send_all(protection_msg()) or send_all(party_msg()) or time.sleep(0.2) for _ in iter(int, 1)], daemon=True).start()
    threading.Thread(target=farm, daemon=True).start()
    while True:
        conn, _ = srv.accept()
        with lock:
            clients.append(conn)
            conn.sendall((json.dumps(pets_msg()) + "\n").encode())
        threading.Thread(target=reader, args=(conn,), daemon=True).start()


if __name__ == "__main__":
    main()
