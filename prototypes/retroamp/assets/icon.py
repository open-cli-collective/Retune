"""Draws Retroamp's icon: `python3 icon.py` writes icon.icns and icon-*.png next to
it, on a Mac.

The colors are those of src/art.rs. Every size is drawn on its own whole pixels,
because shrinking the large one blurs the bars. 32 pixels and less have solid
bars instead of segments.
"""
import struct, subprocess, tempfile, zlib
from pathlib import Path
PANEL,LIGHT,DARK,LCD,GREEN,DIM,BRIGHT,GOLD=0x33364a,0x6f7490,0x14151f,0x05070a,0x25e667,0x123c20,0xd5d8e8,0xe5b94f

def large(c):
    """32 x 32 cells of c pixels, with segmented bars."""
    a=[]; r=lambda x,y,w,h,k: a.append((x*c,y*c,w*c,h*c,k))
    for y in (4,7): r(5,y,22,1,GOLD); r(5,y+1,22,1,DARK)
    r(4,10,24,14,LIGHT); r(4,10,23,13,DARK); r(5,11,22,12,LCD)
    for i,n in enumerate((3,5,4,6,2)):
        for k in range(6): r(6+4*i,21-2*k,3,1,GOLD if k==n-1 else GREEN if k<n else DIM)
    r(5,26,22,2,DARK); r(6,27,21,1,LIGHT); r(12,25,6,5,DARK); r(12,25,5,4,BRIGHT)
    return a
def px64():
    a=[]; r=lambda *v: a.append(v)
    for y in (6,10): r(8,y,36,2,GOLD); r(8,y+2,36,1,DARK)
    r(7,15,38,21,LIGHT); r(7,15,37,20,DARK); r(8,16,36,19,LCD)
    for i,n in enumerate((3,5,4,6,2)):
        for k in range(6): r(9+7*i,32-3*k,5,2,GOLD if k==n-1 else GREEN if k<n else DIM)
    r(8,39,36,3,DARK); r(9,41,35,1,LIGHT); r(18,38,9,7,DARK); r(18,38,8,6,BRIGHT)
    return a
def px32():
    a=[]; r=lambda *v: a.append(v)
    for y in (3,5): r(4,y,18,1,GOLD); r(4,y+1,18,1,DARK)
    r(3,8,20,11,LIGHT); r(3,8,19,10,DARK); r(4,9,18,9,LCD)
    for i,n in enumerate((2,5,3,4)): r(5+4*i,17-n,3,n,GREEN); r(5+4*i,15-n,3,1,GOLD)
    r(4,21,18,1,DARK); r(4,22,18,1,LIGHT); r(8,20,5,4,DARK); r(8,20,4,4,BRIGHT)
    return a
def px16():
    a=[]; r=lambda *v: a.append(v)
    r(2,2,10,1,GOLD); r(2,4,10,6,LCD)
    for i,n in enumerate((2,4,3)): r(3+3*i,9-n,2,n,GREEN); r(3+3*i,9-n,2,1,GOLD)
    r(2,11,10,1,DARK); r(5,11,3,2,BRIGHT)
    return a
# size: body, bevel, content offset, content
SIZES={1024:(832,26,0,large(26)),512:(416,13,0,large(13)),256:(208,6,8,large(6)),128:(104,3,4,large(3)),
       64:(52,2,0,px64()),32:(26,1,0,px32()),16:(14,1,0,px16())}
def render(size):
    body,bev,off,rects=SIZES[size]; m=(size-body)//2; R=body*.225
    img=[[PANEL]*body for _ in range(body)]
    for x,y,w,h,k in rects:
        for j in range(y+off,y+off+h): img[j][x+off:x+off+w]=[k]*w
    def inside(x,y,i,r):
        dx=max(i+r-x,x-(body-i-r),0); dy=max(i+r-y,y-(body-i-r),0)
        return i<=x<=body-i and i<=y<=body-i and dx*dx+dy*dy<=r*r
    q=[(a+.5)/4 for a in range(4)]; edge=int(R)+1
    blank=bytes(4*size); rows=[b'\0'+blank]*m
    for y in range(body):
        out=bytearray(b'\0'+bytes(4*m))
        for x in range(body):
            nx=x<edge or x>=body-edge; ny=y<edge or y>=body-edge
            if (nx and ny) or min(x,y,body-1-x,body-1-y)<bev:
                cs=[(img[y][x] if inside(x+u,y+v,bev,R-bev) else LIGHT if x+u+y+v<body else DARK) for u in q for v in q if inside(x+u,y+v,0,R)]
                n=len(cs)
                out+=bytes(sum(c>>s&255 for c in cs)//n for s in(16,8,0))+bytes([255*n//16]) if n else b'\0\0\0\0'
            else: out+=img[y][x].to_bytes(3,'big')+b'\xff'
        rows.append(bytes(out)+bytes(4*(size-m-body)))
    rows+=[b'\0'+blank]*(size-m-body)
    ch=lambda t,d: struct.pack('>I',len(d))+t+d+struct.pack('>I',zlib.crc32(t+d))
    return b'\x89PNG\r\n\x1a\n'+ch(b'IHDR',struct.pack('>IIBBBBB',size,size,8,6,0,0,0))+ch(b'sRGB',b'\0')+ch(b'IDAT',zlib.compress(b''.join(rows),9))+ch(b'IEND',b'')
with tempfile.TemporaryDirectory(suffix=".iconset") as folder:
    for size in (16, 32, 128, 256, 512):
        (Path(folder) / f"icon_{size}x{size}.png").write_bytes(render(size))
        (Path(folder) / f"icon_{size}x{size}@2x.png").write_bytes(render(size * 2))
    target = Path(__file__).with_name("icon.icns")
    subprocess.run(["iconutil", "-c", "icns", folder, "-o", target], check=True)
# Linux wants a file for each size.
for size in (32, 64, 128, 256):
    Path(__file__).with_name(f"icon-{size}.png").write_bytes(render(size))
