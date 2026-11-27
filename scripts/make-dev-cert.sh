#!/bin/zsh
# Creates a self-signed code-signing certificate "NZBsweeper Development" in the login keychain.
# scripts/bundle.sh signs with it when it exists. An ad-hoc signature changes with every build, so the
# Keychain asks again for the server password after each build; a signature from this certificate stays
# the same, so after one "Always Allow" the Keychain stops asking. Run once per Mac.
# Remove it again with: security delete-identity -c "NZBsweeper Development"
set -euo pipefail

NAME="NZBsweeper Development"
KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"

if security find-certificate -c "$NAME" "$KEYCHAIN" >/dev/null 2>&1; then
  echo "\"$NAME\" is already in the login keychain."
  exit 0
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# macOS's own LibreSSL writes a PKCS#12 file the Keychain can import; Homebrew's OpenSSL 3+ needs -legacy.
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=$NAME" \
  -keyout "$tmp/key.pem" -out "$tmp/cert.pem" \
  -addext "keyUsage=critical,digitalSignature" \
  -addext "extendedKeyUsage=critical,codeSigning" \
  -addext "basicConstraints=critical,CA:false" 2>/dev/null
/usr/bin/openssl pkcs12 -export -inkey "$tmp/key.pem" -in "$tmp/cert.pem" \
  -name "$NAME" -passout pass:nzbsweeper -out "$tmp/id.p12"

# -T lets codesign use the private key without a prompt.
security import "$tmp/id.p12" -k "$KEYCHAIN" -P nzbsweeper -T /usr/bin/codesign
echo "Created \"$NAME\". Builds from scripts/bundle.sh are now signed with it."
