"""Starts the status page over HTTPS.

Uses /certs/cert.pem and /certs/key.pem. If they aren't there, makes a self-signed pair once
(browsers warn about it until you trust it or put a real certificate in its place).
"""

import datetime
import ipaddress
import os
from pathlib import Path

import uvicorn
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import NameOID

CERTS = Path(os.environ.get("CERTS_DIR", "/certs"))
CERT, KEY = CERTS / "cert.pem", CERTS / "key.pem"
NAMES = [n.strip() for n in os.environ.get("STATUS_HOSTNAMES", "").split(",") if n.strip()]


def make_self_signed() -> None:
    key = ec.generate_private_key(ec.SECP256R1())
    names = NAMES + ["localhost"]
    alt = []
    for n in names:
        try:
            alt.append(x509.IPAddress(ipaddress.ip_address(n)))
        except ValueError:
            alt.append(x509.DNSName(n))
    alt.append(x509.IPAddress(ipaddress.ip_address("127.0.0.1")))
    subject = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, names[0])])
    now = datetime.datetime.now(datetime.timezone.utc)
    cert = (
        x509.CertificateBuilder()
        .subject_name(subject).issuer_name(subject)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - datetime.timedelta(minutes=5))
        .not_valid_after(now + datetime.timedelta(days=825))
        .add_extension(x509.SubjectAlternativeName(alt), critical=False)
        .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
        .sign(key, hashes.SHA256())
    )
    CERTS.mkdir(parents=True, exist_ok=True)
    fd = os.open(KEY, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as f:
        f.write(key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                  serialization.NoEncryption()))
    CERT.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
    print(f"Made a self-signed certificate for {', '.join(names)} in {CERTS}", flush=True)


if __name__ == "__main__":
    if not (CERT.is_file() and KEY.is_file()):
        make_self_signed()
    uvicorn.run("app:app", host="0.0.0.0", port=int(os.environ.get("STATUS_LISTEN_PORT", "8443")),
                ssl_certfile=str(CERT), ssl_keyfile=str(KEY), server_header=False, proxy_headers=False)
