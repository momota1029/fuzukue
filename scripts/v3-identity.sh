#!/usr/bin/env bash
# Issue a server and two client identities. Pass the selected folder as --tls
# on the respective machines. Keep each key.pem on its own machine.
set -euo pipefail
umask 077
unset CDPATH

if [[ $# != 1 || -z $1 ]]; then
    echo 'Usage: bash scripts/v3-identity.sh NEW_DIRECTORY' >&2
    exit 2
fi
command -v openssl >/dev/null
# mkdir reserves the destination exclusively, including against another run.
mkdir -- "$1"
cd -- "$1"
printf '*\n' > .gitignore
work=$(mktemp -d .issuer.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
trap 'exit 1' HUP INT TERM

# An ephemeral issuer signs only this group of endpoint keys. Neither
# machine needs its signing key after the pair has been issued.
cat > "$work/extensions.cnf" <<'EOF'
[req]
distinguished_name = subject
[subject]
[issuer]
basicConstraints = critical,CA:TRUE,pathlen:0
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
[server]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = serverAuth
subjectAltName = DNS:fuzukue.local
authorityKeyIdentifier = keyid:always
subjectKeyIdentifier = hash
[client]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = clientAuth
authorityKeyIdentifier = keyid:always
subjectKeyIdentifier = hash
EOF

new_key() {
    openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:prime256v1 -out "$1"
}
new_key "$work/ca.key"
openssl req -new -x509 -sha256 -days 366 -subj '/CN=fuzukue v3 pair' \
    -config "$work/extensions.cnf" -extensions issuer -key "$work/ca.key" -out "$work/ca.pem"

issue() {
    local role=$1 serial=$2 subject=$3 dir="$work/${4:-$1}"
    mkdir "$dir"
    cp "$work/ca.pem" "$dir/ca.pem"
    new_key "$dir/key.pem"
    openssl req -new -sha256 -config "$work/extensions.cnf" \
        -subj "/CN=$subject" -key "$dir/key.pem" -out "$work/$role.csr"
    openssl x509 -req -sha256 -days 365 -set_serial "$serial" \
        -CA "$work/ca.pem" -CAkey "$work/ca.key" \
        -extfile "$work/extensions.cnf" -extensions "$role" \
        -in "$work/$role.csr" -out "$dir/cert.pem"
}
issue server 1 fuzukue.local
issue client 2 'fuzukue v3 client'
issue client 3 'fuzukue v3 client 2' client-2
openssl verify -CAfile "$work/ca.pem" -purpose sslserver -verify_hostname fuzukue.local "$work/server/cert.pem"
openssl verify -CAfile "$work/ca.pem" -purpose sslclient "$work/client/cert.pem" "$work/client-2/cert.pem"
mv "$work/server" "$work/client" "$work/client-2" .
printf 'Server --tls %s/server\nClient --tls %s/client\nClient 2 --tls %s/client-2\n' "$PWD" "$PWD" "$PWD"
