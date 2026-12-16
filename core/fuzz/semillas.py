# Genera las semillas de fuzz_nbt: python3 semillas.py corpus_semilla/fuzz_nbt
# (NBT a mano: un level.dat, un servers.dat y dos entradas hostiles; con el
# byte de modo delante: 0 = tal cual, 1 = lo comprime el objetivo). Las
# `*_gzip` son gzip de verdad en modo 0 (el fuzzer no acierta con el CRC):
# incluidas las «bombas», que ocupan pocos KB y declaran millones de elementos.
import struct, os, sys, gzip
out = sys.argv[1]
os.makedirs(out, exist_ok=True)
def s(x): b=x.encode(); return struct.pack(">H",len(b))+b
def tag(t,name,payload): return bytes([t])+s(name)+payload
def comp(items): return b"".join(items)+b"\0"
def lst(t,items): return bytes([t])+struct.pack(">i",len(items))+b"".join(items)
i8=lambda v:struct.pack(">b",v); i32=lambda v:struct.pack(">i",v); i64=lambda v:struct.pack(">q",v)
f32=lambda v:struct.pack(">f",v); f64=lambda v:struct.pack(">d",v)
data = comp([
 tag(8,"LevelName",s("Mundo")), tag(3,"GameType",i32(0)), tag(1,"Difficulty",i8(2)),
 tag(4,"LastPlayed",i64(1000)), tag(3,"DataVersion",i32(3953)),
 tag(10,"Version",comp([tag(8,"Name",s("1.21")),tag(3,"Id",i32(3953)),tag(1,"Snapshot",i8(0))])),
 tag(6,"BorderSize",f64(59999968.0)), tag(5,"Chance",f32(25.5)),
 tag(10,"GameRules",comp([tag(8,"keepInventory",s("true"))])),
 tag(9,"ServerBrands",lst(8,[s("vanilla"),s("fabric")])),
 tag(10,"Player",comp([tag(9,"Pos",lst(6,[f64(1.5),f64(64.0),f64(-3.25)])),
   tag(9,"Inventory",lst(10,[comp([tag(8,"id",s("minecraft:stone")),tag(1,"Count",i8(3))])])),
   tag(11,"UUID",i32(4)+i32(1)+i32(2)+i32(3)+i32(4))])),
 tag(7,"Blob",i32(3)+bytes([1,254,3])), tag(12,"Longs",i32(2)+i64(9000000000)+i64(-1)),
 tag(9,"Vacia",lst(0,[])),
])
level = tag(10,"",comp([tag(10,"Data",data), tag(8,"Extra",s("fuera"))]))
srv = tag(10,"",comp([tag(9,"servers",lst(10,[
  comp([tag(8,"name",s("Mi servidor")),tag(8,"ip",s("mc.ejemplo.org:25565"))]),
  comp([tag(8,"name",s("")),tag(8,"ip",s("localhost")),tag(1,"hidden",i8(1))])]))]))
mal_end = tag(10,"",comp([tag(9,"x",bytes([0])+i32(3))]))
largo = tag(10,"",comp([tag(7,"x",i32(2147483647))]))
for n,b in [("level_clasico",level),("servers",srv),("lista_end",mal_end),("longitud_enorme",largo)]:
    open(os.path.join(out,n),"wb").write(b"\0"+b)  # modo 0 = tal cual
    open(os.path.join(out,n+"_gz"),"wb").write(b"\1"+b)  # modo 1 = el objetivo lo comprime

# Textos en UTF-8 corriente que al escribirse en CESU-8 ocupan más (NUL: 2 bytes,
# emoji: 6): `write_level` rechaza los que pasan de 65535 y escribe los que caben.
for n,t in [("texto_nul_40000",tag(8,"x",s("\0"*40000))),
            ("texto_emoji_16383",tag(8,"x",s("\U0001F600"*16383))),
            ("texto_nul_justo",tag(8,"x",s("\0"*32767))),
            ("texto_emoji_justo",tag(8,"x",s("\U0001F600"*10922)))]:
    open(os.path.join(out,n),"wb").write(b"\0"+tag(10,"",comp([t])))

# gzip ya hecho, en modo 0 (mtime fijo: la semilla sale siempre igual).
def gz(b): return gzip.compress(b, 9, mtime=0)
# nbt::check suma lo que ocuparía en memoria (MAX_COSTE = 64 MiB): 56 bytes por
# hueco de lista (el Vec se duplica: 4, 8, ... 2^20), unos 360 por tabla de
# compuesto no vacío, 24 por lista no vacía. Cada «en el tope» es lo más que cabe
# de su forma (con margen); cada bomba, lo que el tope de elementos de antes
# (2^20 en total) dejaba pasar.
TOPE = 1 << 20  # bytes en una lista: 56 cada uno (con 2^20 + 1 serían 112 MiB de una vez)
ENTRADAS = 7 << 16  # entradas de un solo compuesto: 7/8 de 2^19 huecos (42 MB de tabla)
UN_CAMPO = 143000  # compuestos {"": 0b}: 14 MB de la lista y 364 por tabla
UN_ELEMENTO = 210000  # listas de un byte: 14 MB de la lista y 248 por Vec de 4
CASI = (1 << 19) - 1  # unos 215 MB y 150 MB vivos, en 3,8 y 4,6 KB de gzip
def lista_bytes(n): return tag(10,"",comp([tag(9,"x",bytes([1])+i32(n)+bytes(n))]))
def campos(n): return tag(10,"",comp([tag(1,"x",i8(0))]*n))
def servidores_vacios(n): return tag(10,"",comp([tag(9,"servers",bytes([10])+i32(n)+bytes(n))]))
def compuestos_de_un_campo(n): return tag(10,"",comp([tag(9,"x",bytes([10])+i32(n)+bytes([1,0,0,0,0])*n)]))
def listas_de_un_elemento(n): return tag(10,"",comp([tag(9,"x",bytes([9])+i32(n)+bytes([1,0,0,0,1,0])*n)]))
for n,b in [("level_clasico",level),("servers",srv),
            ("bomba_lista",lista_bytes(4000000)),            # 4 M de bytes: 224 MB en Value
            ("bomba_servidores",servidores_vacios(4000000)),  # 4 M de DatServer
            ("bomba_compuestos",compuestos_de_un_campo(CASI)),
            ("bomba_listas",listas_de_un_elemento(CASI)),
            ("lista_en_el_tope",lista_bytes(TOPE)),           # lo más que se admite
            ("servidores_en_el_tope",servidores_vacios(TOPE)),
            ("compuestos_en_el_tope",compuestos_de_un_campo(UN_CAMPO)),
            ("listas_en_el_tope",listas_de_un_elemento(UN_ELEMENTO)),
            ("campos_en_el_tope",campos(ENTRADAS)),           # la mayor tabla hash de un compuesto
            ("bomba_campos",campos(ENTRADAS + 1)),            # una entrada de más: 2^20 huecos, 85 MB
            ("bomba_ceros",bytes(64 * 1024 * 1024 + 1))]:     # 64 MiB: pasa del tope de MAX_LEVEL_BYTES
    open(os.path.join(out,n+"_gzip"),"wb").write(b"\0"+gz(b))
