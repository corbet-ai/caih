#!/usr/bin/env python3
"""Prompt-cache audit of the creditrun runs of one day (read-only, numbers only).

usage: python3 -I cacheaudit.py YYYY-MM-DD [--turns] [--examples]      (the day is by file mtime, CET)

Reads ~/.local/state/creditrun/*.jsonl (the SDK messages: per-turn usage and the result's per-model table) and the matching
Claude Code session transcripts under ~/.claude/projects/*/<session_id>.jsonl (message timestamps, for the gap between turns).
Prints, per run: fresh input, 5m and 1h cache writes, cache reads, output, read share and the cost split; then totals per model,
the cache misses by cause (a gap over 290 s = the five-minute lifetime ran out; otherwise a changed prefix), the misses by the
tool call that preceded them (the long wait), and what the one-hour cache or waits of at most 270 s would have saved.
Prices are USD per MTok from the official prompt caching page (checked 2026-12-13): update RATE when they change.
"""
import glob, json, os, sys, datetime, statistics, collections

DAY = sys.argv[1]
CET = datetime.timezone(datetime.timedelta(hours=1))
# USD per MTok from the official prompt-caching page (base, 5m write, 1h write, read, output)
RATE = {
    "claude-sonnet-5-5": (2.0, 2.5, 4.0, 0.10, 10.0),
    "claude-opus-5-5": (4.0, 5.0, 8.0, 0.20, 20.0),
    "claude-haiku-5-5": (0.10, 0.125, 0.20, 0.01, 0.50),
}
home = os.path.expanduser("~")
sess_index = {}
for p in glob.glob(f"{home}/.claude/projects/*/*.jsonl"):
    sess_index[os.path.basename(p)[:-6]] = p


def ts(s):
    return datetime.datetime.fromisoformat(s.replace("Z", "+00:00")).timestamp()


def transcript_times(path):
    """message id -> timestamp of the (last) assistant entry"""
    out = {}
    try:
        for l in open(path, encoding="utf-8"):
            try:
                d = json.loads(l)
            except Exception:
                continue
            if d.get("type") == "assistant":
                m = d.get("message") or {}
                if m.get("id") and d.get("timestamp"):
                    out[m["id"]] = ts(d["timestamp"])
    except OSError:
        pass
    return out


rows = []
misses = []  # (run, model, lost_tokens, gap, cause)
for f in sorted(glob.glob(f"{home}/.local/state/creditrun/*.jsonl")):
    mt = datetime.datetime.fromtimestamp(os.path.getmtime(f), CET).strftime("%Y-%m-%d")
    if mt != DAY:
        continue
    name = os.path.basename(f)[:-6]
    cur_msgs, msgs, result = [], [], None
    for l in open(f, encoding="utf-8"):
        try:
            d = json.loads(l)
        except Exception:
            continue
        if d.get("_type") == "SystemMessage" and d.get("subtype") == "init":
            cur_msgs = []
        elif d.get("_type") == "AssistantMessage" and d.get("usage"):
            cur_msgs.append(d)
        elif d.get("_type") == "ResultMessage":
            msgs, result = cur_msgs, d  # last completed run wins (a name can be reused)
            cur_msgs = []
    if not result or not msgs:
        continue
    sid = result.get("session_id")
    times = transcript_times(sess_index.get(sid, "")) if sid in sess_index else {}
    # unique API responses, per lineage (main thread vs sub-agent)
    tooldesc = collections.defaultdict(list)
    for d in msgs:
        for b in (d.get("content") or []):
            if isinstance(b, dict) and b.get("name"):
                inp = b.get("input") or {}
                tooldesc[d.get("message_id")].append((b["name"], str(inp.get("command") or inp.get("description") or inp.get("subagent_type") or "")[:300]))
    seen, lineages = set(), collections.defaultdict(list)
    for d in msgs:
        mid = d.get("message_id")
        if mid in seen:
            continue
        seen.add(mid)
        lineages[d.get("parent_tool_use_id")].append(d)
    tot = collections.Counter()
    cost = 0.0
    comp = collections.Counter()  # USD by component
    mu = result.get("model_usage") or {}
    model_main = max(mu, key=lambda m: mu[m].get("costUSD") or 0) if mu else msgs[0]["model"]
    first_read = first_create = None
    for lin, ds in lineages.items():
        prev_total = None
        prev_t = None
        prev_mid = None
        for i, d in enumerate(ds):
            u = d["usage"]
            cc = u.get("cache_creation") or {}
            c5 = cc.get("ephemeral_5m_input_tokens", 0) or 0
            c1 = cc.get("ephemeral_1h_input_tokens", 0) or 0
            if c5 + c1 == 0:
                c5 = u.get("cache_creation_input_tokens", 0) or 0
            rd = u.get("cache_read_input_tokens", 0)
            inp = u.get("input_tokens", 0)
            out = u.get("output_tokens", 0)
            r = RATE.get(d["model"], RATE["claude-sonnet-5-5"])
            tot["input"] += inp; tot["c5"] += c5; tot["c1"] += c1; tot["read"] += rd; tot["out"] += out
            comp["input"] += inp * r[0] / 1e6; comp["write"] += (c5 * r[1] + c1 * r[2]) / 1e6
            comp["read"] += rd * r[3] / 1e6; comp["out"] += out * r[4] / 1e6
            t = times.get(d["message_id"])
            total = inp + c5 + c1 + rd
            if lin is None and i == 0:
                first_read, first_create = rd, c5 + c1
            if prev_total is not None:
                lost = prev_total - rd
                gap = (t - prev_t) if (t and prev_t) else None
                if lost > 0.1 * prev_total and lost > 2000:
                    cause = "ttl" if (gap and gap > 290) else ("unknown_gap" if gap is None else "prefix")
                    misses.append((name, d["model"], lost, gap, cause, lin is not None, tooldesc.get(prev_mid, [])))
            prev_total, prev_t, prev_mid = total, t, d["message_id"]
    # authoritative totals (all models, sub-agents, background haiku calls) from the result message
    tot = collections.Counter(); comp = collections.Counter(); sdkcost = 0.0
    bym = {}
    for m, u in mu.items():
        r = RATE.get(m, RATE["claude-sonnet-5-5"])
        i_ = u.get("inputTokens", 0) or 0
        w5 = u.get("cacheCreationEphemeral5mInputTokens", 0) or 0
        w1 = u.get("cacheCreationEphemeral1hInputTokens", 0) or 0
        rd_ = u.get("cacheReadInputTokens", 0) or 0
        o_ = u.get("outputTokens", 0) or 0
        if w5 + w1 == 0:
            w5 = u.get("cacheCreationInputTokens", 0) or 0
        tot["input"] += i_; tot["c5"] += w5; tot["c1"] += w1; tot["read"] += rd_; tot["out"] += o_
        comp["input"] += i_ * r[0] / 1e6; comp["write"] += (w5 * r[1] + w1 * r[2]) / 1e6; comp["read"] += rd_ * r[3] / 1e6; comp["out"] += o_ * r[4] / 1e6
        sdkcost += u.get("costUSD", 0) or 0
        bym[m] = (w5, w1, rd_, i_)
    cwd = None
    allin = tot["input"] + tot["c5"] + tot["c1"] + tot["read"]
    rows.append(dict(bym=bym, 
        name=name, model=model_main.replace("claude-", ""), turns=result["num_turns"],
        api=sum(len(v) for v in lineages.values()), subs=sum(1 for k in lineages if k is not None),
        fresh=tot["input"], c5=tot["c5"], c1=tot["c1"], read=tot["read"], out=tot["out"],
        share=tot["read"] / allin if allin else 0, sdk=result.get("total_cost_usd"), est=sum(comp.values()),
        wshare=comp["write"] / max(sum(comp.values()), 1e-9), rshare=comp["read"] / max(sum(comp.values()), 1e-9),
        oshare=comp["out"] / max(sum(comp.values()), 1e-9), fr=first_read, fc=first_create,
        dur=result["duration_ms"] / 1000, ok=not result["is_error"], hastimes=bool(times), comp=dict(comp),
    ))

print(f"day {DAY} CET: {len(rows)} runs with a result")
hdr = "name model turns api sub fresh c5m c1h read out read% sdk$ est$ write$% read$% out$% 1st_read 1st_create dur_s ok times"
print(hdr)
for r in rows:
    sdk_s = f"{r['sdk']:.2f}" if r['sdk'] is not None else "unknown"
    print(f"{r['name'][:28]} {r['model']} {r['turns']} {r['api']} {r['subs']} {r['fresh']} {r['c5']} {r['c1']} {r['read']} {r['out']} "
          f"{r['share']:.3f} {sdk_s} {r['est']:.2f} {r['wshare']:.2f} {r['rshare']:.2f} {r['oshare']:.2f} {r['fr']} {r['fc']} {r['dur']:.0f} {int(r['ok'])} {int(r['hastimes'])}")


def agg(rs, label):
    if not rs:
        return
    S = lambda k: sum(r[k] for r in rs)
    allin = S("fresh") + S("c5") + S("c1") + S("read")
    est = S("est")
    sdks = [r["sdk"] for r in rs if r["sdk"] is not None]
    sdk_total = f"${sum(sdks):.2f}" if len(sdks) == len(rs) else "unknown"
    sdk_med = f"${statistics.median(sdks):.2f}" if len(sdks) == len(rs) else "unknown"
    comp = collections.Counter()
    for r in rs:
        comp.update(r["comp"])
    print(f"AGG {label}: runs={len(rs)} turns_med={statistics.median(r['turns'] for r in rs)} fresh={S('fresh')} c5m={S('c5')} c1h={S('c1')} "
          f"read={S('read')} out={S('out')} read_share={S('read')/max(allin,1):.3f} sdk={sdk_total} est=${est:.2f} "
          f"$input={comp['input']:.2f} $write={comp['write']:.2f} ({comp['write']/max(est,1e-9):.0%}) $read={comp['read']:.2f} ({comp['read']/max(est,1e-9):.0%}) $out={comp['out']:.2f} ({comp['out']/max(est,1e-9):.0%})")
    fr = [r["fr"] for r in rs if r["fr"] is not None] or [0]; fc = [r["fc"] for r in rs if r["fc"] is not None] or [0]
    print(f"    first turn: read median {statistics.median(fr)} create median {statistics.median(fc)}; per-run median: cost {sdk_med}")


agg(rows, "all")
for m in sorted({r["model"] for r in rows}):
    agg([r for r in rows if r["model"] == m], m)

print("\nCACHE MISSES (a turn that lost >10% and >2000 tokens of the previous turn's prefix)")
bycause = collections.defaultdict(lambda: [0, 0, 0.0])
for (name, model, lost, gap, cause, sub, td) in misses:
    r = RATE.get(model, RATE["claude-sonnet-5-5"])
    extra = lost * (r[1] - r[3]) / 1e6  # re-written at 5m write price instead of read price
    k = cause + ("+sub" if sub else "")
    bycause[k][0] += 1; bycause[k][1] += lost; bycause[k][2] += extra
for k, (n, lost, extra) in sorted(bycause.items()):
    print(f"  cause={k}: events={n} tokens_rewritten={lost} extra_cost_usd={extra:.2f}")
gaps = [m[3] for m in misses if m[3] is not None]
if gaps:
    print("  miss gaps (s), sorted:", sorted(round(g) for g in gaps)[:60])
if "--turns" in sys.argv:
    for m in misses[:80]:
        print("  ", m)

# ---- scenario: one-hour TTL for the main conversation and sub-agents ----
print("\nSCENARIO 1h TTL (all cache writes at the 1h price; re-writes after a gap <= 3600 s become reads)")
W5 = collections.Counter(); W1 = collections.Counter(); L = collections.Counter(); L2 = collections.Counter()
for r in rows:
    for m, (w5, w1, rd, i) in r["bym"].items():
        W5[m] += w5
        W1[m] += w1
for (name, model, lost, gap, cause, sub, td) in misses:
    if cause == "ttl" and gap is not None and gap <= 3600:
        L[model] += lost
    elif cause == "ttl":
        L2[model] += lost
tot_old = tot_new = 0.0
for m in set(W5) | set(W1):
    r = RATE.get(m, RATE["claude-sonnet-5-5"])
    lost = min(L[m], W5[m])
    old = (W5[m] * r[1] + W1[m] * r[2]) / 1e6
    new = (W5[m] - lost + W1[m]) * r[2] / 1e6 + lost * r[3] / 1e6
    tot_old += old; tot_new += new
    print(f"  {m}: write_tokens={W5[m] + W1[m]} ttl_rewritten={lost} (gap>3600: {L2[m]}) write_cost_now=${old:.2f} write+reads_with_1h=${new:.2f} saving=${old-new:.2f}")
print(f"  TOTAL now ${tot_old:.2f} -> 1h ${tot_new:.2f}; saving ${tot_old-tot_new:.2f} of est total ${sum(r['est'] for r in rows):.2f}")
# gap histogram of all ttl events
g = sorted(m[3] for m in misses if m[4] == "ttl" and m[3] is not None)
if g:
    print("  ttl miss gap seconds: n=%d min=%d median=%d p90=%d max=%d" % (len(g), g[0], g[len(g)//2], g[int(len(g)*0.9)], g[-1]))
# by run: how concentrated are ttl misses
byrun = collections.Counter()
for (name, model, lost, gap, cause, sub, td) in misses:
    if cause == "ttl": byrun[name] += 1
print("  runs with >=1 ttl miss:", len(byrun), "of", len(rows), "; top runs:", byrun.most_common(8))
# first-turn picture
cold = [r for r in rows if r["fr"] == 0]
print(f"  first turn cold (no read at all): {len(cold)} of {len(rows)} runs; first-turn create median {statistics.median([r['fc'] for r in rows if r['fc'] is not None] or [0])}")

import re
CLS = [("ci or queue wait", r"ci|queue|wait|check"), ("cargo/nix/make build", r"cargo|nix |nix-|make |rustc|moon"),
       ("kubectl/ssh/curl wait", r"kubectl|ssh |curl|until |timeout "), ("sleep", r"\bsleep\b")]
def classify(td):
    if not td: return "no tool (text/thinking only)"
    for name, cmd in td:
        if name in ("Task", "Agent"): return "subagent (Task/Agent)"
    for name, cmd in td:
        for lab, rx in CLS:
            if re.search(rx, cmd): return lab
    return "other:" + ",".join(sorted({n for n, _ in td}))[:40]
print("\nTTL MISSES BY PRECEDING TOOL CALL")
agg = collections.defaultdict(lambda: [0, 0, 0.0, []])
for (name, model, lost, gap, cause, sub, td) in misses:
    if cause != "ttl": continue
    r = RATE.get(model, RATE["claude-sonnet-5-5"])
    a = agg[classify(td)]; a[0] += 1; a[1] += lost; a[2] += lost * (r[1] - r[3]) / 1e6; a[3].append(gap)
for k, (n, lost, ex, gs) in sorted(agg.items(), key=lambda kv: -kv[1][2]):
    print(f"  {k}: events={n} tokens_rewritten={lost} extra_usd={ex:.2f} gap_median={statistics.median(gs):.0f}s")
if "--examples" in sys.argv:
    for m in misses:
        if m[4] == "ttl": print("  EX", m[0], round(m[3]), classify(m[6]), [c[:70] for _, c in m[6]][:2])

# ---- per-run oracle: 1h only for runs where it pays; and the policy "1h when the run has >=2 ttl misses" ----
print("\nPER-RUN 1h DECISION")
perrun = collections.defaultdict(lambda: collections.Counter())
for (name, model, lost, gap, cause, sub, td) in misses:
    if cause == "ttl" and gap is not None and gap <= 3600:
        perrun[name]["lost_" + model] += lost; perrun[name]["n"] += 1
tot_orc = 0.0; tot_pol = 0.0; npay = 0; npol = 0
for r in rows:
    pr = perrun.get(r["name"])
    s_ = 0.0
    for m, (w5, w1, rd, i) in r["bym"].items():
        rt = RATE.get(m, RATE["claude-sonnet-5-5"])
        lost = min((pr or {}).get("lost_" + m, 0), w5)
        s_ += lost * (rt[1] - rt[3]) / 1e6 - (w5 - lost) * (rt[2] - rt[1]) / 1e6
    if s_ > 0:
        tot_orc += s_; npay += 1
    if pr and pr["n"] >= 2:
        tot_pol += s_; npol += 1
print(f"  oracle (1h only where it pays): {npay} runs, saving ${tot_orc:.2f}/day of ${sum(r['est'] for r in rows):.2f}")
print(f"  policy '1h for runs with >=2 expiries' (hindsight): {npol} runs, net ${tot_pol:.2f}/day")

# ---- details for the report ----
pol = []
for r in rows:
    pr = perrun.get(r["name"])
    if pr and pr["n"] >= 2:
        s_ = 0.0
        for m, (w5, w1, rd, i) in r["bym"].items():
            rt = RATE.get(m, RATE["claude-sonnet-5-5"]); lost = min(pr.get("lost_" + m, 0), w5)
            s_ += lost * (rt[1] - rt[3]) / 1e6 - (w5 - lost) * (rt[2] - rt[1]) / 1e6
        pol.append((r["name"], r["model"], r["sdk"], s_, pr["n"]))
if pol:
    names = {p[0] for p in pol}
    others = [r["sdk"] for r in rows if r["name"] not in names]
    known_others = [c for c in others if c is not None]
    other_mean = f"${statistics.mean(known_others):.2f}" if known_others else "n/a"
    pol_costs = [p[2] for p in pol if p[2] is not None]
    pol_mean = f"${statistics.mean(pol_costs):.2f}" if pol_costs else "unknown"
    shares = [p[3] / p[2] for p in pol if p[2]]  # a run with no cost has no share
    share = f"{statistics.mean(shares):.0%}" if shares else "n/a"
    print(f"POLICY GROUP: {len(pol)} runs, mean cost {pol_mean}, mean saving ${statistics.mean(p[3] for p in pol):.2f} ({share} of their cost), median saving ${statistics.median(p[3] for p in pol):.2f}; others: {len(others)} runs mean cost {other_mean}")
# chunked waits: each expiry replaced by k = ceil(gap/270)-1 extra warm turns that read the previous context
sv = 0.0; ex = 0.0
for (name, model, lost, gap, cause, sub, td) in misses:
    if cause == "ttl" and gap:
        rt = RATE.get(model, RATE["claude-sonnet-5-5"]); k = -(-int(gap) // 270) - 1
        sv += lost * (rt[1] - rt[3]) / 1e6; ex += k * (lost * rt[3] / 1e6 + 200 * rt[4] / 1e6)
print(f"CHUNKED WAITS (<=270 s per tool call): avoided rewrite cost ${sv:.2f}, extra warm turns ${ex:.2f}, net ${sv-ex:.2f}/day")
print("by model medians: ", {m: (statistics.median(cs) if (cs := [r['sdk'] for r in rows if r['model'] == m and r['sdk'] is not None]) else "unknown") for m in {r['model'] for r in rows} if m != '<synthetic>'})
