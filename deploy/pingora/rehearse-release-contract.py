#!/usr/bin/env python3
"""Exercise an existing puller's read-only health check on an isolated Linux fixture."""

import argparse
import importlib.util
import os
import subprocess
import tempfile
import time
from contextlib import chdir
from pathlib import Path
from types import SimpleNamespace

TEMPLATE = Path(__file__).resolve().with_name("pingap.toml.template")


def rehearse(binary, puller, port):
    spec=importlib.util.spec_from_file_location("puller",puller)
    p=importlib.util.module_from_spec(spec)
    spec.loader.exec_module(p)
    root=Path.cwd()
    active=root/"site/atom-3d"
    staged=root/".atom-3d-stage-fixture"
    ip="192.0.2.10"
    port=str(port)
    for label,dest in (("previous", active),("candidate",staged)):
        for route,(file,mime) in p.ROUTES.items():
            f=dest/file
            f.parent.mkdir(parents=True,exist_ok=True)
            f.write_bytes((label+" "+file+"\n").encode()+b"\x00sample")
            if file == "pkg/atom3d.js": f.write_bytes(f.read_bytes()*8192)
    sample=Path("sample-data/v1/test.xyz")
    (active/sample).parent.mkdir(parents=True)
    (active/sample).write_bytes(b"abcdef0123456789"*128)
    (staged/sample).parent.mkdir(parents=True)
    os.link(active/sample,staged/sample)
    data=TEMPLATE.read_text()
    for name,value in dict(HTTPS_BIND="127.0.0.1:"+port,CERTIFICATE=root/"cert.pem",PRIVATE_KEY=root/"key.pem",DOCUMENT_ROOT=root/"site",CERT_SCAN_INTERVAL="5s").items():
        data=data.replace("@"+name+"@",str(value))
    Path("test.toml").write_text(data)
    subprocess.run(["openssl","req","-x509","-newkey","rsa:2048","-nodes","-sha256","-days","1","-subj","/CN=Fixture","-addext","subjectAltName=IP:"+ip,"-keyout","key.pem","-out","cert.pem"],check=True,capture_output=True)
    command=[str(binary),"--conf","test.toml","--strict","--threads","1"]
    subprocess.run(command+["--test"],check=True)
    run=subprocess.run
    link=["--noproxy","*","--cacert",str(root/"cert.pem"),"--connect-to",ip+":443:127.0.0.1:"+port]
    def reroute(argv,**kwargs):
        at=argv.index("--resolve")
        args=argv[:at]+link+argv[at+2:]
        return run(args,**kwargs)
    p.subprocess=SimpleNamespace(run=reroute)
    def rangecheck():
        o=run(["curl","-fsS","--max-time","5",*link,"-H","Accept-Encoding: identity","-H","Range: bytes=5-17","-D","-","https://"+ip+"/atom-3d/"+str(sample)],capture_output=True,check=True).stdout
        header,body=o.split(b"\r\n\r\n",1)
        assert b" 206" in header.splitlines()[0] and b"content-range: bytes 5-17/" in header.lower()
        assert body==(active/sample).read_bytes()[5:18]
    with open("service.log","wb") as log:
      server=subprocess.Popen(command,stdout=log,stderr=log)
      try:
        for _ in range(20):
            if run(["curl","-fsS","--max-time","1",*link,"https://"+ip+"/atom-3d/"],capture_output=True).returncode==0:
                break
            time.sleep(.2)
        phases=[p.identity(active),p.identity(staged)]
        for i in (0,1,0):
            if p.identity(active) != phases[i]:
                p.exchange(active,staged)
            assert p.identity(active)==phases[i]
            p.healthy(active,ip)
            rangecheck()
            print("PASS active slot",i,"nine identity byte/MIME checks and sample Range",flush=True)
      finally:
        server.terminate()
        try: server.wait(timeout=2)
        except subprocess.TimeoutExpired: server.kill(); server.wait()

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pingap", type=Path)
    parser.add_argument("pinned_puller", type=Path)
    parser.add_argument("--port", type=int, default=18449)
    args = parser.parse_args()
    if not 1024 <= args.port <= 65535:
        parser.error("--port must be an unprivileged TCP port")
    binary, puller = args.pingap.resolve(strict=True), args.pinned_puller.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="pingora-contract-") as folder, chdir(folder):
        rehearse(binary, puller, args.port)
