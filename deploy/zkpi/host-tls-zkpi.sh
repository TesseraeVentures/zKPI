#!/usr/bin/env bash
# Get the Let's Encrypt certificate for zkpi.whether.market and turn on the https site. Run
# once as root on the host, after deploy/zkpi/host-install-zkpi.sh and once the Cloudflare
# record for zkpi.whether.market exists (proxied is fine: the challenge goes over plain http
# through Cloudflare to the port 80 site).
#
#   /opt/whether-zkpi/current/deploy/zkpi/host-tls-zkpi.sh ops@whether.market
#
# Safe to run again. certbot's own timer renews the certificate and the deploy hook reloads
# nginx.
set -euo pipefail

EMAIL="${1:?the ACME contact email}"
SITE=zkpi.whether.market
ACME=/var/www/whether-zkpi-acme

[ "$(id -u)" -eq 0 ] || { echo "run as root"; exit 1; }
[ -L "/etc/nginx/sites-enabled/$SITE-http.conf" ] \
  || { echo "the port 80 site is not enabled: run host-install-zkpi.sh first"; exit 1; }
getent ahosts "$SITE" >/dev/null || { echo "$SITE does not resolve yet: add the DNS record first"; exit 1; }

certbot certonly --webroot -w "$ACME" --cert-name "$SITE" -d "$SITE" \
  --non-interactive --agree-tos --email "$EMAIL" --keep-until-expiring \
  --deploy-hook "systemctl reload nginx"
[ -f "/etc/letsencrypt/live/$SITE/fullchain.pem" ] || { echo "no certificate after certbot"; exit 1; }

ln -sfn "/etc/nginx/sites-available/$SITE.conf" "/etc/nginx/sites-enabled/$SITE.conf"
if ! nginx -t; then
  rm -f "/etc/nginx/sites-enabled/$SITE.conf"
  echo "nginx rejected the https site; it is left off"
  exit 1
fi
systemctl reload nginx
echo "https is on for $SITE"
