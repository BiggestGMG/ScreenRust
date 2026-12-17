"""Writes assets/screenrust.ico into a built exe as icon group 1: python tools/set_icon.py <exe>"""
import ctypes as c, ctypes.wintypes as w, struct, sys, pathlib

ico = (pathlib.Path(__file__).parent.parent / 'assets' / 'screenrust.ico').read_bytes()
k = c.WinDLL('kernel32', use_last_error=True)
k.BeginUpdateResourceW.restype = w.HANDLE
k.BeginUpdateResourceW.argtypes = [w.LPCWSTR, w.BOOL]
k.UpdateResourceW.argtypes = [w.HANDLE, c.c_void_p, c.c_void_p, w.WORD, c.c_char_p, w.DWORD]
k.EndUpdateResourceW.argtypes = [w.HANDLE, w.BOOL]

def check(ok):
    if not ok:
        raise c.WinError(c.get_last_error())

handle = k.BeginUpdateResourceW(sys.argv[1], False)
check(handle)
count = struct.unpack_from('<H', ico, 4)[0]
group = struct.pack('<HHH', 0, 1, count)
for i in range(count):
    width, height, colors, zero, planes, bits, size, offset = struct.unpack_from('<BBBBHHII', ico, 6 + 16 * i)
    check(k.UpdateResourceW(handle, 3, i + 1, 0x409, ico[offset:offset + size], size))   # RT_ICON
    group += struct.pack('<BBBBHHIH', width, height, colors, zero, planes, bits, size, i + 1)
check(k.UpdateResourceW(handle, 14, 1, 0x409, group, len(group)))                         # RT_GROUP_ICON
check(k.EndUpdateResourceW(handle, False))
