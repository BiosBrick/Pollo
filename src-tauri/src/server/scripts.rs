//! Comandi fissi del cruscotto, in `sh` comune a tutti i sistemi.

// Le sessioni senza terminale spesso non hanno le cartelle di amministrazione.
pub const PATH: &str = "export LC_ALL=C PATH=\"$PATH:/usr/sbin:/sbin:/usr/local/sbin:/usr/local/bin:/opt/homebrew/bin:/opt/podman/bin\"\n";

pub const SNAPSHOT: &str = r#"s=$(uname -s)
echo @os; echo "system=$s"; echo "kernel=$(uname -r)"
(. /etc/os-release 2>/dev/null && echo "name=$PRETTY_NAME")
[ "$s" != Darwin ] || echo "name=$(sw_vers -productName) $(sw_vers -productVersion)"
echo "cpus=$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || grep -c ^processor /proc/cpuinfo 2>/dev/null)"
if [ "$s" = Linux ]; then
echo @up; cat /proc/uptime
echo @load; cat /proc/loadavg
echo @cpu; head -n 1 /proc/stat
echo @mem; cat /proc/meminfo
echo @net; cat /proc/net/dev
echo @ps; ps -eo pid=,user=,pcpu=,pmem=,comm= --sort=-pcpu 2>/dev/null | head -n 20
ps -eo pcpu= >/dev/null 2>&1 || { echo @top; top -b -n 1 2>/dev/null | head -n 40; }
else
echo @boot; echo "$(date +%s) $(sysctl -n kern.boottime)"
echo @load; sysctl -n vm.loadavg
if [ "$s" = Darwin ]; then
echo @cputop; top -l 2 -n 0 -s 1 | grep '^CPU usage'
echo @vmstat; sysctl hw.memsize; vm_stat
else
echo @cptime; sysctl -n kern.cp_time
echo @vm; sysctl hw.physmem hw.pagesize vm.stats.vm.v_free_count vm.stats.vm.v_inactive_count vm.stats.vm.v_laundry_count vm.stats.vm.v_cache_count kstat.zfs.misc.arcstats.size
fi
echo @netstat; netstat -ibn
echo @ps; ps -axr -o pid= -o user= -o pcpu= -o pmem= -o comm= | head -n 20
fi 2>/dev/null
echo @df; $(command -v timeout >/dev/null && echo timeout 5) df -Pk 2>/dev/null"#;

pub const SERVICES: &str = r#"if [ -d /run/systemd/system ]; then echo @systemd; systemctl list-units --type=service --all --no-legend --no-pager --plain
elif command -v rc-status >/dev/null; then echo @openrc; rc-status --all
else case $(uname -s) in
Darwin) echo @launchd; launchctl list;;
FreeBSD|DragonFly) echo @bsd
for f in $(service -e); do n=${f##*/}
case $(service "$n" status 2>&1) in *"is not running"*) echo "$n dead";; *"is running"*) echo "$n running";; *) echo "$n unknown";; esac
done;;
*) command -v service >/dev/null && l=$(service --status-all 2>/dev/null) && echo @sysv && printf '%s\n' "$l";;
esac fi"#;

// Podman senza amministratore cerca qui i dati dell'utente.
pub const RUNTIME: &str = "d=/run/user/$(id -u); [ -n \"$XDG_RUNTIME_DIR\" ] || [ ! -d \"$d\" ] || export XDG_RUNTIME_DIR=\"$d\"\n";

pub const CONTAINERS: &str = "n=0
t=$(command -v timeout >/dev/null && echo timeout 10)
for e in docker podman; do
command -v $e >/dev/null 2>&1 || continue
# Un comando `docker` che in realtà è Podman darebbe tutto due volte.
[ $e = podman ] || case $(docker --version 2>/dev/null) in *odman*) command -v podman >/dev/null && continue;; esac
n=1; echo \"@$e\"
if l=$($e ps -a --format '{{.Names}}\t{{.State}}\t{{.Status}}\t{{.Image}}\t{{.Labels}}' 2>&1); then
printf '%s\\n' \"$l\"
echo @stats; $t $e stats --no-stream --format '{{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}' 2>&1
else echo @problem; printf '%s\\n' \"$l\"; fi
done
[ $n = 1 ]";

pub const PORTS: &str = r#"case $(uname -s) in
Linux) if l=$(ss -ltnpH 2>/dev/null); then echo @ss; else l=$(netstat -ltnp 2>/dev/null) || exit 1; echo @netstat; fi; printf '%s\n' "$l";;
FreeBSD|DragonFly) echo @sockstat; sockstat -46l -P tcp;;
# `netstat` vede tutte le porte, `lsof` sa i nomi dei programmi dell'utente.
*) echo @netstat; netstat -an -p tcp || exit 1; echo @lsof; lsof -nP -iTCP -sTCP:LISTEN 2>/dev/null; true;;
esac"#;

/// Mette in `$@` l'azione `a` sul servizio `t`, con il gestore che c'è.
pub const SERVICE: &str = r#"if [ -d /run/systemd/system ]; then set -- systemctl "$a" "$t"
elif command -v rc-service >/dev/null; then set -- rc-service "$t" "$a"
else set -- service "$t" "$a"; fi"#;
