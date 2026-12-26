mv "$P" "$D/torno" 2>/dev/null || exit 0
umask 077
{
systemctl stop shellhen-modifica.service
systemctl stop $U.timer
put || { sleep 2; put; }
} >"$D/registro" 2>&1 </dev/null
if [ $? = 0 ]; then : >"$D-tornato.$id"; rm -rf "$D"; else mv "$D" "$D-guasto.$id"; fi
exit 0
