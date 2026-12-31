# Adds the Tapline CA to the system trust store of a rooted device or emulator, until its next reboot.
# Runs on the device as root: sh install_ca.sh <certificate file>
set -e
# Some root managers run su in a private view of the file system, where nothing we mount would
# reach the apps. Continue in the one that Android itself uses.
if [ -z "$TAPLINE_NS" ] && [ "$(readlink /proc/self/ns/mnt)" != "$(readlink /proc/1/ns/mnt)" ] &&
  nsenter --mount=/proc/1/ns/mnt -- /system/bin/sh -c true 2>/dev/null; then
  export TAPLINE_NS=1
  exec nsenter --mount=/proc/1/ns/mnt -- /system/bin/sh "$0" "$@"
fi
CERT="$1"
SYS=/system/etc/security/cacerts
APEX=/apex/com.android.conscrypt/cacerts
TMP=/data/local/tmp/tapline-cacerts

rm -rf "$TMP"
mkdir -p -m 700 "$TMP"
# Android 14 and later read certificates from the Conscrypt module.
if [ -d "$APEX" ]; then cp "$APEX"/* "$TMP"/; else cp "$SYS"/* "$TMP"/; fi
cp "$CERT" "$TMP"/

# A temporary filesystem covers the read-only directory; nothing on /system is modified.
mount -t tmpfs tmpfs "$SYS"
cp "$TMP"/* "$SYS"/
chown root:root "$SYS"/*
chmod 644 "$SYS"/*
chcon u:object_r:system_file:s0 "$SYS" "$SYS"/*
rm -rf "$TMP" "$CERT"

if [ -d "$APEX" ]; then
  # Every app has its own mount namespace, inherited from zygote.
  for Z in $(pidof zygote zygote64); do
    nsenter --mount=/proc/$Z/ns/mnt -- /bin/mount --bind "$SYS" "$APEX"
    for P in $(ps -o PID= --ppid "$Z"); do
      nsenter --mount=/proc/$P/ns/mnt -- /bin/mount --bind "$SYS" "$APEX" 2>/dev/null || true
    done
  done
  mount --bind "$SYS" "$APEX"
fi
echo tapline-ca-installed
