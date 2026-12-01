import json
def cs(b): return (-sum(b)) & 0xff
def h(b): return bytes(b).hex()
def ub(x): return bytes.fromhex(x)
FL=[("syn",0x80),("ack",0x40),("eak",0x20),("rst",0x10),("sleep",0x08)]
def pkt(flags,seq,ack,sid,payload=b""):
    c=0
    for n,m in FL:
        if n in flags: c|=m
    L=9 if not payload else 10+len(payload)
    hd=bytes([0xff,0x5a,L>>8,L&0xff,c,seq,ack,sid])
    out=hd+bytes([cs(hd)])
    if payload: out+=payload+bytes([cs(payload)])
    return out
def param(i,data): return (4+len(data)).to_bytes(2,'big')+i.to_bytes(2,'big')+data
def msg(i,params): body=b"".join(param(a,b) for a,b in params); return b"\x40\x40"+(6+len(body)).to_bytes(2,'big')+i.to_bytes(2,'big')+body
def s(t): return t.encode()+b"\0"
# check captured packets: the iPhone, CFMOTO and auth packets below come from carjack's tests
# (https://github.com/cfraz89/carjack, MIT or Apache-2.0), with credit.
caps={
 "IPHONE_DEVICE_INFO":"ff5a001f4046780288404000154e09000f0000546573744465766963650004",
 "IPHONE_WIFI_REQUEST":"ff5a005540477802514040004b4300002600000005000001001d000130313233343536373839414243444546303132333435363700001f000100050000010016000130323a30303a30303a30303a30303a303100aa",
 "IPHONE_AUTH_CHALLENGE":"ff5a003440447702764040002aaa0200240000295edc4346f01a343d579fdff9562f18662a4ad76eeb0059ee81b10f16c682665e",
 "IPHONE_TIME_UPDATE":"ff5a002740a0f801be4040001d4e0b000c0000000000006a6edf2d0006000102580005000200b2",
 "IPHONE_LANGUAGE_UPDATE":"ff5a001740a1f801bd4040000d4e0a00070000656e0041",
 "IPHONE_WIRELESS_CARPLAY_UPDATE":"ff5a001540a2f801bc4040000b4e0d00050000010f",
 "CFMOTO_ACK":"ff5a000940e7a600d1",
 "AUTH_OK":"ff5a00104 0a3e602cc40400006aa05cb".replace(" ",""),
}
for k,v in caps.items():
    b=ub(v); L=int.from_bytes(b[2:4],'big')
    print(k, "len_ok",L==len(b), "hcs",cs(b[:8])==b[8], "pcs", (cs(b[9:-1])==b[-1]) if len(b)>9 else None)

T={}
def add(fn,name,inp,out=None,err=False):
    c={"name":name,"input":inp}
    if err: c["error"]=True
    else: c["output"]=out
    T.setdefault(fn,[]).append(c)
def P(flags,seq,ack,sid,payload=""): return {"control":flags,"seq":seq,"ack":ack,"session_id":sid,"payload":payload}

AUTHCH=ub(caps["IPHONE_AUTH_CHALLENGE"])
# checksum
add("checksum","header of a bare acknowledgement (captured)","ff5a000940e7a600",0xd1)
add("checksum","payload of AuthenticationSucceeded (captured)","40400006aa05",0xcb)
add("checksum","empty input is 0","",0)
add("checksum","single zero byte","00",0)
add("checksum","single one byte","01",255)
add("checksum","sum wraps modulo 256","ffff",2)
add("checksum","sum of exactly 256 is 0","8080",0)

# encode_packet
add("encode_packet","bare acknowledgement is 9 bytes (captured)",P(["ack"],0xe7,0xa6,0),"ff5a000940e7a600d1")
add("encode_packet","AuthenticationSucceeded on session 2 (captured)",P(["ack"],0xa3,0xe6,2,"40400006aa05"),caps["AUTH_OK"])
add("encode_packet","authentication challenge from an iPhone (captured)",P(["ack"],0x44,0x77,2,AUTHCH[9:-1].hex()),caps["IPHONE_AUTH_CHALLENGE"])
SYNP=ub("0101100003e801f40f00020002")
add("encode_packet","SYN with a head unit's parameters",P(["syn"],0x2b,0,0,SYNP.hex()),h(pkt(["syn"],0x2b,0,0,SYNP)))
add("encode_packet","SYN plus ACK",P(["ack","syn"],0x9d,0x2b,0,SYNP.hex()),h(pkt(["syn","ack"],0x9d,0x2b,0,SYNP)))
add("encode_packet","no flags",P([],0,0,0),h(pkt([],0,0,0)))
add("encode_packet","every flag",P(["sleep","rst","eak","ack","syn"],255,255,255),h(pkt(["syn","ack","eak","rst","sleep"],255,255,255)))
add("encode_packet","a flag listed twice counts once",P(["ack","ack"],1,2,3),h(pkt(["ack"],1,2,3)))
add("encode_packet","one-byte payload",P(["ack"],1,2,3,"00"),h(pkt(["ack"],1,2,3,b"\0")))
big=bytes(range(256))*2
add("encode_packet","512-byte payload, length field crosses one byte",P(["ack"],7,8,1,big.hex()),h(pkt(["ack"],7,8,1,big)))
add("encode_packet","seq above 255 is an error",P(["ack"],256,0,0),err=True)
add("encode_packet","negative ack is an error",P(["ack"],0,-1,0),err=True)
add("encode_packet","session id above 255 is an error",P(["ack"],0,0,300),err=True)
add("encode_packet","unknown flag is an error",P(["fin"],0,0,0),err=True)

# decode_packet
def D(flags,seq,ack,sid,payload=""): return P(flags,seq,ack,sid,payload)
add("decode_packet","bare acknowledgement (captured)","ff5a000940e7a600d1",D(["ack"],0xe7,0xa6,0))
add("decode_packet","AuthenticationSucceeded (captured)",caps["AUTH_OK"],D(["ack"],0xa3,0xe6,2,"40400006aa05"))
add("decode_packet","authentication challenge from an iPhone (captured)",caps["IPHONE_AUTH_CHALLENGE"],D(["ack"],0x44,0x77,2,AUTHCH[9:-1].hex()))
add("decode_packet","SYN",h(pkt(["syn"],0x2b,0,0,SYNP)),D(["syn"],0x2b,0,0,SYNP.hex()))
add("decode_packet","every flag",h(pkt(["syn","ack","eak","rst","sleep"],1,2,3)),D(["syn","ack","eak","rst","sleep"],1,2,3))
r=bytearray(pkt(["ack"],1,2,3)); r[4]|=0x07; r[8]=cs(r[:8])
add("decode_packet","reserved control bits are ignored",h(r),D(["ack"],1,2,3))
add("decode_packet","512-byte payload",h(pkt(["ack"],7,8,1,big)),D(["ack"],7,8,1,big.hex()))
add("decode_packet","empty input is an error","",err=True)
add("decode_packet","eight bytes is too short","ff5a000940e7a600",err=True)
add("decode_packet","wrong start bytes","ff5b000940e7a600d0",err=True)
add("decode_packet","detect sequence is not a packet","ff550200ee10",err=True)
add("decode_packet","bad header checksum","ff5a000940e7a600d2",err=True)
b=bytearray(ub(caps["AUTH_OK"])); b[-1]^=1
add("decode_packet","bad payload checksum",h(b),err=True)
add("decode_packet","truncated payload",caps["AUTH_OK"][:-2],err=True)
add("decode_packet","trailing bytes after the packet",caps["AUTH_OK"]+"00",err=True)
def rawhdr(L,c=0x40,seq=1,ack=2,sid=0):
    hd=bytes([0xff,0x5a,L>>8,L&0xff,c,seq,ack,sid]); return hd+bytes([cs(hd)])
add("decode_packet","length field below 9 is an error",h(rawhdr(8)),err=True)
add("decode_packet","length field of 10 is an error",h(rawhdr(10)+b"\x00"),err=True)

# split_stream
def F(flags,seq,ack,sid,payload=""): d={"type":"packet"}; d.update(P(flags,seq,ack,sid,payload)); return d
DET={"type":"detect"}
A=caps["CFMOTO_ACK"]; OK=caps["AUTH_OK"]
FA=F(["ack"],0xe7,0xa6,0); FOK=F(["ack"],0xa3,0xe6,2,"40400006aa05")
def S(frames,skipped=0,rest=""): return {"frames":frames,"skipped":skipped,"rest":rest}
add("split_stream","empty input","",S([]))
add("split_stream","detect sequence (captured)","ff550200ee10",S([DET]))
add("split_stream","detect repeated twice","ff550200ee10ff550200ee10",S([DET,DET]))
add("split_stream","one whole packet (captured)",A,S([FA]))
add("split_stream","two packets in one buffer",A+OK,S([FA,FOK]))
add("split_stream","detect then a packet","ff550200ee10"+A,S([DET,FA]))
add("split_stream","garbage before a detect is skipped","0102030405ff550200ee10",S([DET],5))
add("split_stream","garbage containing ff is skipped","ff00ff01"+A,S([FA],4))
add("split_stream","only garbage","000102",S([],3))
add("split_stream","garbage ending in ff keeps the ff","0001ff",S([],2,"ff"))
add("split_stream","a lone ff is kept","ff",S([],0,"ff"))
add("split_stream","partial detect waits","ff5502",S([],0,"ff5502"))
add("split_stream","short ff55 that cannot become a detect is an error","ff5507",err=True)
add("split_stream","partial header waits",A[:10],S([],0,A[:10]))
add("split_stream","partial payload waits",OK[:-4],S([],0,OK[:-4]))
add("split_stream","whole packet then a partial one",A+OK[:14],S([FA],0,OK[:14]))
add("split_stream","garbage, packet, garbage, partial detect","aa"+A+"bbcc"+"ff55",S([FA],3,"ff55"))
add("split_stream","ff55 that is not a detect is an error","ff5503000000",err=True)
add("split_stream","bad header checksum is an error","ff5a000940e7a600d2",err=True)
add("split_stream","bad header checksum is an error before the payload arrives",OK[:16]+"ff"[:0] if False else ("ff5a00104" "0a3e602cd4040"),err=True)
b=bytearray(ub(OK)); b[-1]^=1
add("split_stream","bad payload checksum is an error",h(b),err=True)
add("split_stream","an error fails the whole call",A+h(b),err=True)
add("split_stream","length field of 10 is an error",h(rawhdr(10)),err=True)

# syn
SYND={"version":1,"max_outstanding":1,"max_packet_length":4096,"retransmit_timeout_ms":1000,"cumulative_ack_timeout_ms":500,"max_retransmissions":15,"max_cumulative_acks":0,"sessions":[{"id":2,"type":0,"version":2}]}
def synb(d):
    o=bytes([d["version"],d["max_outstanding"]])+d["max_packet_length"].to_bytes(2,'big')+d["retransmit_timeout_ms"].to_bytes(2,'big')+d["cumulative_ack_timeout_ms"].to_bytes(2,'big')+bytes([d["max_retransmissions"],d["max_cumulative_acks"]])
    for s_ in d["sessions"]: o+=bytes([s_["id"],s_["type"],s_["version"]])
    return o
assert synb(SYND)==SYNP
AB=dict(SYND,max_outstanding=127,max_packet_length=65535,retransmit_timeout_ms=2000,cumulative_ack_timeout_ms=1000,max_retransmissions=30,max_cumulative_acks=6,sessions=[{"id":1,"type":0,"version":1},{"id":2,"type":2,"version":1}])
NOS=dict(SYND,sessions=[])
add("encode_syn","CFMOTO dash parameters (captured)",SYND,SYNP.hex())
add("encode_syn","AUTO BOX style parameters, two sessions",AB,h(synb(AB)))
add("encode_syn","no sessions",NOS,h(synb(NOS)))
add("encode_syn","max_packet_length above 65535 is an error",dict(SYND,max_packet_length=65536),err=True)
add("encode_syn","session id above 255 is an error",dict(SYND,sessions=[{"id":256,"type":0,"version":1}]),err=True)
add("decode_syn","CFMOTO dash parameters (captured)",SYNP.hex(),SYND)
add("decode_syn","AUTO BOX style parameters, two sessions",h(synb(AB)),AB)
add("decode_syn","no sessions",h(synb(NOS)),NOS)
UNK=dict(SYND,sessions=[{"id":3,"type":9,"version":1}])
add("decode_syn","unknown session type is kept as a number",h(synb(UNK)),UNK)
add("decode_syn","nine bytes is too short",SYNP[:9].hex(),err=True)
add("decode_syn","a partial session entry is an error",SYNP.hex()+"03",err=True)

# messages
def M(i,params): return {"id":i,"params":[{"id":a,"data":b.hex()} for a,b in params]}
TIME=[(0,(0x6a6edf2d).to_bytes(8,'big')),(1,(600).to_bytes(2,'big')),(2,b"\0")]
add("encode_message","DeviceTimeUpdate from an iPhone (captured)",M(0x4e0b,TIME),ub(caps["IPHONE_TIME_UPDATE"])[9:-1].hex())
add("encode_message","DeviceLanguageUpdate from an iPhone (captured)",M(0x4e0a,[(0,s("en"))]),ub(caps["IPHONE_LANGUAGE_UPDATE"])[9:-1].hex())
add("encode_message","DeviceInformationUpdate",M(0x4e09,[(0,s("TestDevice"))]),ub(caps["IPHONE_DEVICE_INFO"])[9:-1].hex())
add("encode_message","WirelessCarPlayUpdate",M(0x4e0d,[(0,b"\x01")]),ub(caps["IPHONE_WIRELESS_CARPLAY_UPDATE"])[9:-1].hex())
add("encode_message","no parameters",M(0x5702,[]),"404000065702")
add("encode_message","AuthenticationSucceeded (captured)",M(0xaa05,[]),"40400006aa05")
add("encode_message","empty parameter data",M(0xaa00,[(0,b"")]),h(msg(0xaa00,[(0,b"")])))
add("encode_message","repeated parameter ids keep their order",M(0x1d01,[(1,b"\x02"),(1,b"\x01")]),h(msg(0x1d01,[(1,b"\x02"),(1,b"\x01")])))
add("encode_message","an id in no table is still big-endian",M(0x1234,[]),"404000061234")
add("encode_message","message id above 65535 is an error",M(0x10000,[]),err=True)
add("encode_message","parameter id above 65535 is an error",{"id":1,"params":[{"id":70000,"data":""}]},err=True)

WIFIREQ=ub(caps["IPHONE_WIFI_REQUEST"])[9:-1]
wired=[(0,b"\x01"),(1,s("0123456789ABCDEF01234567"))]; wl=[(0,b"\x01"),(1,s("02:00:00:00:00:01"))]
def grp(ps): return b"".join(param(a,b) for a,b in ps)
assert msg(0x4300,[(0,grp(wired)),(1,grp(wl))])==WIFIREQ, "wifireq mismatch"
add("decode_messages","DeviceTimeUpdate from an iPhone (captured)",ub(caps["IPHONE_TIME_UPDATE"])[9:-1].hex(),[M(0x4e0b,TIME)])
add("decode_messages","AuthenticationSucceeded (captured)","40400006aa05",[M(0xaa05,[])])
add("decode_messages","authentication challenge from an iPhone (captured)",AUTHCH[9:-1].hex(),[M(0xaa02,[(0,AUTHCH[9+10:-1])])])
add("decode_messages","CarPlayAvailability with both bearers, identifiers replaced",WIFIREQ.hex(),[M(0x4300,[(0,grp(wired)),(1,grp(wl))])])
two=msg(0x4e0b,TIME)+msg(0x4e0a,[(0,s("en"))])
add("decode_messages","two messages back to back",h(two),[M(0x4e0b,TIME),M(0x4e0a,[(0,s("en"))])])
add("decode_messages","empty parameter data",h(msg(0xaa00,[(0,b"")])),[M(0xaa00,[(0,b"")])])
add("decode_messages","empty input is an error","",err=True)
add("decode_messages","wrong start bytes","404100065702",err=True)
add("decode_messages","message length below 6 is an error","404000055702",err=True)
add("decode_messages","message length past the end is an error","404000085702",err=True)
add("decode_messages","trailing bytes that are not a message","40400006570200",err=True)
add("decode_messages","parameter length below 4 is an error","4040000a5702" "00030001",err=True)
add("decode_messages","parameter past the end of its message is an error","4040000a5702" "00050001",err=True)
add("decode_messages","partial parameter header is an error","404000085702" "0005",err=True)

# groups
WIFICFG=[(0,s("CarPlay-1234")),(1,s("12345678")),(2,b"\x9d"),(3,s("fe80::1234:5678:9abc:def0"))]
add("encode_group","Wi-Fi group as in CarPlayStartSession",[{"id":a,"data":b.hex()} for a,b in WIFICFG],h(grp(WIFICFG)))
add("encode_group","empty list",[], "")
add("decode_group","wired bearer group, identifier replaced",grp(wired).hex(),[{"id":a,"data":b.hex()} for a,b in wired])
add("decode_group","Wi-Fi group as in CarPlayStartSession",h(grp(WIFICFG)),[{"id":a,"data":b.hex()} for a,b in WIFICFG])
add("decode_group","a parameter with empty data","00040007",[{"id":7,"data":""}])
add("decode_group","empty data is not a group","",err=True)
add("decode_group","a string is not a group",s("TestDevice").hex(),err=True)
add("decode_group","three bytes is too short","000400",err=True)
add("decode_group","parameter length below 4","00030001",err=True)
add("decode_group","parameter past the end","0006000101",err=True)

# values
add("encode_string","ASCII (captured)","en","656e00")
add("encode_string","empty string","", "00")
add("encode_string","non-ASCII is UTF-8","Café","436166c3a900")
add("decode_string","NUL-terminated (captured)","656e00","en")
add("decode_string","no terminator","656e","en")
add("decode_string","only a terminator","00","")
add("decode_string","empty data","", "")
add("decode_string","bytes after the first NUL are ignored","616200636400","ab")
add("decode_string","UTF-8","c3a900","é")
add("decode_string","invalid UTF-8 is an error","ff00",err=True)
add("encode_uint","one byte",{"value":157,"size":1},"9d")
add("encode_uint","two bytes (captured)",{"value":600,"size":2},"0258")
add("encode_uint","four bytes",{"value":7000,"size":4},"00001b58")
add("encode_uint","eight bytes (captured)",{"value":0x6a6edf2d,"size":8},"000000006a6edf2d")
add("encode_uint","largest eight-byte value",{"value":18446744073709551615,"size":8},"ffffffffffffffff")
add("encode_uint","zero",{"value":0,"size":2},"0000")
add("encode_uint","value too big for its size",{"value":256,"size":1},err=True)
add("encode_uint","negative value",{"value":-1,"size":4},err=True)
add("encode_uint","size 3 is an error",{"value":1,"size":3},err=True)
add("decode_uint","one byte","9d",157)
add("decode_uint","two bytes","0258",600)
add("decode_uint","four bytes (captured)","00001b58",7000)
add("decode_uint","eight bytes","ffffffffffffffff",18446744073709551615)
add("decode_uint","empty is an error","",err=True)
add("decode_uint","three bytes is an error","000102",err=True)
add("decode_uint","five bytes is an error","0001020304",err=True)
add("decode_uint16_list","message id list","1d021d03aa05",[0x1d02,0x1d03,0xaa05])
add("decode_uint16_list","one id","4301",[0x4301])
add("decode_uint16_list","empty is an error","",err=True)
add("decode_uint16_list","odd length is an error","430143",err=True)

add("encode_uint","largest two-byte value",{"value":65535,"size":2},"ffff")
add("encode_uint","value too big for four bytes",{"value":4294967296,"size":4},err=True)
add("encode_syn","negative timeout is an error",dict(SYND,retransmit_timeout_ms=-1),err=True)
add("decode_string","invalid UTF-8 after the first NUL is ignored","6100ff","a")
import yaml
class Q(str): pass
yaml.SafeDumper.add_representer(str, lambda d,v: d.represent_scalar('tag:yaml.org,2002:str', v, style='"'))
order=["checksum","encode_packet","decode_packet","split_stream","encode_syn","decode_syn","encode_message","decode_messages","encode_group","decode_group","encode_string","decode_string","encode_uint","decode_uint","decode_uint16_list"]
hdr='''version: "0.1.0"

# Conformance cases for iap2. See SPEC.md, section Testing.
# Bytes are lowercase hex strings. Cases marked (captured) use bytes recorded
# from a real CarPlay head unit or iPhone.
'''
out=hdr
for k in order:
    out+="\n"+yaml.safe_dump({k:T[k]},sort_keys=False,allow_unicode=True,width=4096,default_flow_style=None)
import re
out=re.sub(r'^(\s*-?\s*)"([a-z_0-9]+)":', r"\1\2:", out, flags=re.M)
open("tests.yaml","w").write(out)
print({k:len(v) for k,v in T.items()}, sum(len(v) for v in T.values()), sum(1 for v in T.values() for c in v if "(captured)" in c["name"]))
