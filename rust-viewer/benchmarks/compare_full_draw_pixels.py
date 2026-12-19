# Standard-library RGB8 PNG comparison for original/analytic sphere captures.
import collections,json,pathlib,struct,sys,zlib
def png(path):
    b=path.read_bytes(); assert b[:8]==b'\x89PNG\r\n\x1a\n'; chunks=[]; off=8
    while off<len(b):
        n,k=struct.unpack_from('>I4s',b,off); data=b[off+8:off+8+n]; off+=n+12
        if k==b'IHDR': width,height,depth,types,_,_,inter=struct.unpack('>IIBBBBB',data)
        if k==b'IDAT': chunks.append(data)
    bands={2:3,6:4}[types]; assert depth==8 and inter==0
    raw=zlib.decompress(b''.join(chunks)); stride=width*bands; prev=bytearray(stride); out=bytearray()
    def paeth(a,b,c):
        p=a+b-c; aa,bb,cc=abs(p-a),abs(p-b),abs(p-c)
        return a if aa<=bb and aa<=cc else (b if bb<=cc else c)
    for j in range(height):
        pos=j*(stride+1); f=raw[pos]; row=bytearray(raw[pos+1:pos+stride+1])
        if f==1:
            for i in range(bands,stride): row[i]=(row[i]+row[i-bands])&255
        elif f==2:
            for i in range(stride): row[i]=(row[i]+prev[i])&255
        elif f in (3,4):
            for i in range(stride):
                a=row[i-bands] if i>=bands else 0; b=prev[i]; c=prev[i-bands] if i>=bands else 0
                row[i]=(row[i]+((a+b)//2 if f==3 else paeth(a,b,c)))&255
        else: assert f==0
        if bands==3: out.extend(row)
        else:
            for i in range(0,stride,4):out.extend(row[i:i+3])
        prev=row
    return width,height,out

def compare(prefix,n,reference="original",candidate="raster-direct"):
    aw,ah,a=png(prefix/f'{reference}-{n}.png'); bw,bh,b=png(prefix/f'{candidate}-{n}.png')
    assert (aw,ah)==(bw,bh)
    freq=collections.Counter(zip(a[::3],a[1::3],a[2::3])); bg=freq.most_common(1)[0][0]
    orig=rs=union=miss=diff=total=0; hist=collections.Counter()
    for x,y in zip(zip(a[::3],a[1::3],a[2::3]),zip(b[::3],b[1::3],b[2::3])):
        orig+=x!=bg; rs+=y!=bg
        if x!=bg or y!=bg:
            union+=1; miss+=(x==bg)!=(y==bg)
            m=max(abs(i-j) for i,j in zip(x,y)); diff+=(m>0); hist[m]+=1
            total+=sum(abs(i-j) for i,j in zip(x,y))
    assert orig>10000 and rs>10000,'blank render'
    q=0
    for k,v in sorted(hist.items()):
        q+=v
        if q>=union*.95: p95=k;break
    return dict(atoms=n,width=aw,height=ah,bg=list(bg),originalNonBackground=orig,rasterNonBackground=rs,
        unionPixels=union,coverageDifference=miss,changedPixels=diff,meanChannelError=total/(3*union),
        p95MaxChannelError=p95,maxChannelError=max(hist))
if __name__ == '__main__':
    import argparse
    parser = argparse.ArgumentParser()
    parser.add_argument('directory', type=pathlib.Path)
    parser.add_argument('counts', type=int, nargs='*')
    parser.add_argument('--reference', default='original')
    parser.add_argument('--candidate', default='raster-direct')
    args = parser.parse_args()
    counts = args.counts or [24576, 10000000]
    print(json.dumps([compare(args.directory, n, args.reference, args.candidate) for n in counts]))
