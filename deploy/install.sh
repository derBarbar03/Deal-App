#!/bin/sh
# Installiert deal-server als systemd-Dienst. Aufruf: sudo ./install.sh ./deal-server
# Mehrfach ausführbar (Update: neue Binary einspielen, Dienst neu starten).
set -eu

BIN="${1:-./deal-server}"
HERE="$(cd "$(dirname "$0")" && pwd)"

if [ "$(id -u)" -ne 0 ]; then
    echo "Bitte mit sudo ausführen." >&2
    exit 1
fi
if [ ! -f "$BIN" ]; then
    echo "Programm nicht gefunden: $BIN" >&2
    exit 1
fi

id deal-app >/dev/null 2>&1 || useradd --system --home-dir /var/lib/deal-app --shell /usr/sbin/nologin deal-app
install -m 755 "$BIN" /usr/local/bin/deal-server
install -m 755 "$HERE/dealctl" /usr/local/bin/dealctl
install -d -o deal-app -g deal-app -m 700 /var/lib/deal-app
install -m 644 "$HERE/deal-server.service" /etc/systemd/system/deal-server.service

if [ ! -f /var/lib/deal-app/config.json ]; then
    sudo -u deal-app env DEAL_APP_DATA=/var/lib/deal-app /usr/local/bin/deal-server init-config
    echo
    echo "Nächste Schritte:"
    echo "  1. E-Mail eintragen:   sudo -u deal-app nano /var/lib/deal-app/config.json   (Abschnitt \"email\")"
    echo "  2. Test-Mail senden:   dealctl test-mail"
    echo "  3. Dienst starten:     sudo systemctl enable --now deal-server"
    echo "  4. Log ansehen:        journalctl -u deal-server -f"
else
    systemctl daemon-reload
    if systemctl is-enabled --quiet deal-server; then
        systemctl restart deal-server
        echo "deal-server aktualisiert und neu gestartet."
    fi
fi
systemctl daemon-reload
