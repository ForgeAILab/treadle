# Project-store test daemons retain these files on stdout and stderr.
function finish_file() {
    if (regular && !named) { incomplete = 1; uncertain[pid] = "?" }
}
function test_path(path) {
    return path ~ /\/(treadle-(projects|updates-cli|terminals|agent-env|merge|check|settle|state|review|cua|fixture|cleanup|test)[^\/]*|tr-(sub|machine|cost)[^\/]*|b7-[^\/]*|th[fmp][^\/]*)\//
}
function fixture_host(path, directory, line, marked) {
    if (path !~ /\/pty-hosts\/[^\/]+\/host\.log( \(deleted\))?$/) return 0
    if (test_path(path)) return 1
    directory = path
    sub(/\/host\.log( \(deleted\))?$/, "/fixture-owner.json", directory)
    marked = ((getline line < directory) > 0)
    close(directory)
    return marked
}
/^p/ { finish_file(); pid = substr($0, 2); regular = 0; named = 0; next }
/^f/ { finish_file(); regular = 0; named = 0; next }
/^tREG$/ { regular = 1; next }
/^n/ {
    named = 1
    path = substr($0, 2)
    if (regular && (path !~ /^\// || pid !~ /^[0-9]+$/)) { incomplete = 1; uncertain[pid] = path }
    if (regular && path ~ /\/treadle-projects-[^\/]*\// && path ~ /\/(\.treadle\/daemon\.log|run\/server\.log)( \(deleted\))?$/) {
        leaked[pid] = path
    } else if (regular && fixture_host(path)) {
        leaked[pid] = path
    } else if (regular && path ~ /\((deleted|unlinked|revoked|unknown)\)$/) {
        incomplete = 1
        uncertain[pid] = path
    }
}
END {
    finish_file()
    count = 0
    for (pid in leaked) {
        print pid, leaked[pid]
        count++
    }
    for (pid in uncertain) print pid, uncertain[pid]
    if (incomplete) {
        print "Could not identify all daemon log files." > "/dev/stderr"
        exit 2
    }
    exit (count ? 1 : 0)
}
