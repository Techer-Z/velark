# Reads what `lines report` printed and lists every figure in which another transport is ahead of
# velark, so that nobody has to pick them:
#
#   awk -f crates/velark-compare/tests/behind.awk report.md
#
# Shares, rates and processor time count when the ranges of the runs do not touch. Ages count when
# the 99th percentile is lower by more than 1 ms and a tenth. More "failed" runs do not count.
function trim(s) { gsub(/^ +| +$/, "", s); return s }
function number(s) { s = trim(s); return s == "lost" ? 1e9 : s + 0 }
# Low, high and what to show of a cell. False if it holds no figure.
function parse(cell,    part) {
    sub(/, [0-9]+ failed/, "", cell)
    cell = trim(cell)
    if (cell !~ /[0-9]|lost/) return 0
    if (split(cell, part, "/") == 3) {
        shown = trim(part[2]); low = high = number(part[2])
        return 1
    }
    split(cell, part, /[ (–)]+/)
    shown = part[1]
    low = part[2] == "" ? shown + 0 : part[2] + 0
    high = part[3] == "" ? shown + 0 : part[3] + 0
    return 1
}
BEGIN { FS = "|" }
/^## / { program = substr($0, 4); next }
/^\*\*/ { figure = $0; gsub(/\*\*/, "", figure); next }
/^\| Line/ { columns = NF - 1; for (i = 3; i <= columns; i++) name[i] = trim($i); next }
/^\|---/ || !/^\|/ { next }
{
    # The first column is velark.
    if (!parse($3)) next
    mine = shown; best = low; worst = high; ahead = ""
    ages = figure ~ /p99/; rate = figure ~ /Mbit/
    for (i = 4; i <= columns; i++) {
        if (name[i] ~ /^velark/ || !parse($i)) continue
        if (ages ? low + 1 < best && low * 1.1 < best : rate ? low > worst : high < best)
            ahead = ahead (ahead == "" ? "" : ", ") name[i] " " shown
    }
    if (ahead == "") next
    if (program != last) printf "\n**%s**\n\n| Figure | Line | velark | Ahead of it |\n|---|---|--:|---|\n", program
    last = program
    title = figure
    sub(/p50 \/ p99 \/ p99.9/, "p99", title)
    printf "| %s | %s | %s | %s |\n", title, trim($2), mine, ahead
}
