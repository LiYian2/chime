"""Run once on the Linux host. Only the TLS leaf private key may reach disk."""

import argparse
import ipaddress
import os
from datetime import datetime, timedelta, timezone
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID


def name(common):
    return x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, common)])


def cert_template(subject, issuer, key, signer, now, days, ca):
    return (
        x509.CertificateBuilder()
        .subject_name(name(subject))
        .issuer_name(name(issuer))
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - timedelta(minutes=10))
        .not_valid_after(now + timedelta(days=days))
        .add_extension(
            x509.BasicConstraints(ca=ca, path_length=0 if ca else None), critical=True
        )
        .add_extension(
            x509.KeyUsage(
                digital_signature=not ca,
                content_commitment=False,
                key_encipherment=False,
                data_encipherment=False,
                key_agreement=False,
                key_cert_sign=ca,
                crl_sign=ca,
                encipher_only=False,
                decipher_only=False,
            ),
            critical=True,
        )
        .add_extension(
            x509.SubjectKeyIdentifier.from_public_key(key.public_key()), critical=False
        )
        .add_extension(
            x509.AuthorityKeyIdentifier.from_issuer_public_key(signer.public_key()),
            critical=False,
        )
        .add_extension(
            x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), critical=False
        )
    )


def issue(ip, directory):
    if (
        not ip.is_private
        or ip.is_multicast
        or ip.is_unspecified
        or ip.is_link_local
        or not any(
            ip in ipaddress.ip_network(block)
            for block in (
                "10.0.0.0/8",
                "172.16.0.0/12",
                "192.168.0.0/16",
                "127.0.0.0/8",
            )
        )
    ):
        raise ValueError("仅供单个私有地址使用")
    directory.mkdir(mode=0o700, parents=True, exist_ok=False)
    now = datetime.now(timezone.utc)
    issuer = f"Chime Research {ip} {now:%Y%m%d} Mobile"
    signer = ec.generate_private_key(ec.SECP256R1())
    leaf = ec.generate_private_key(ec.SECP256R1())
    root = (
        cert_template(issuer, issuer, signer, signer, now, 366, True)
        .add_extension(
            x509.NameConstraints(
                permitted_subtrees=[
                    x509.IPAddress(ipaddress.ip_network(f"{ip}/32")),
                    x509.DNSName("chime-research.invalid"),
                ],
                excluded_subtrees=None,
            ),
            critical=True,
        )
        .sign(signer, hashes.SHA256())
    )
    server = (
        cert_template("Chime Research", issuer, leaf, signer, now, 365, False)
        .add_extension(
            x509.SubjectAlternativeName([x509.IPAddress(ip)]), critical=False
        )
        .sign(signer, hashes.SHA256())
    )
    del signer
    (directory / "server.key").write_bytes(
        leaf.private_bytes(
            serialization.Encoding.PEM,
            serialization.PrivateFormat.PKCS8,
            serialization.NoEncryption(),
        )
    )
    for pem, der, cert in [
        ("server.pem", "server.cer", server),
        ("issuer.pem", "mobile.cer", root),
    ]:
        (directory / pem).write_bytes(cert.public_bytes(serialization.Encoding.PEM))
        (directory / der).write_bytes(cert.public_bytes(serialization.Encoding.DER))
        print(
            der,
            cert.fingerprint(hashes.SHA256()).hex(),
            cert.not_valid_after_utc.isoformat(),
        )


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ip", type=ipaddress.IPv4Address)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    issue(args.ip, args.directory)
