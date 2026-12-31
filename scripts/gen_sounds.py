"""生成自制短音效包（纯 stdlib，48 kHz / 16-bit / mono），输出到 assets/sounds/。

用法：python scripts/gen_sounds.py
事件名对应 MainWindow::playSound() 的文件名（不含扩展名）。
"""
import math
import os
import struct
import wave

SR = 48000
OUT = os.path.normpath(os.path.join(os.path.dirname(__file__), "..", "assets", "sounds"))
os.makedirs(OUT, exist_ok=True)


def tone(freq, dur, amp, harmonics=(1.0, 0.22, 0.06)):
    n = int(SR * dur)
    attack = int(SR * 0.006)
    release = int(SR * 0.02)
    tau = dur / 2.2
    out = []
    for i in range(n):
        t = i / SR
        env = math.exp(-t / tau)
        if i < attack:
            env *= i / attack
        if i > n - release:
            env *= max(0.0, (n - i) / release)
        v = sum(a * math.sin(2 * math.pi * freq * (k + 1) * t) for k, a in enumerate(harmonics))
        out.append(amp * env * v / sum(harmonics))
    return out


def notes(specs, total=None):
    """specs: [(freq, dur, start, amp), ...] -> 采样列表"""
    end = total or max(s + d for _, d, s, _ in specs)
    buf = [0.0] * int(SR * end)
    for freq, dur, start, amp in specs:
        seg = tone(freq, dur, amp)
        off = int(SR * start)
        for i, v in enumerate(seg):
            if off + i < len(buf):
                buf[off + i] += v
    return buf


def write(name, buf):
    peak = max(1e-9, max(abs(v) for v in buf))
    scale = min(1.0, 0.5 / peak)
    data = b"".join(struct.pack("<h", int(max(-1.0, min(1.0, v * scale)) * 32767)) for v in buf)
    path = os.path.join(OUT, name)
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes(data)
    print(f"{name}: {len(buf) / SR * 1000:.0f} ms")


# 自己连上：上行两音
write("connected.wav", notes([(523.25, 0.10, 0.00, 0.20), (783.99, 0.16, 0.09, 0.18)]))
# 自己断开：下行两音
write("disconnected.wav", notes([(783.99, 0.10, 0.00, 0.17), (523.25, 0.17, 0.09, 0.15)]))
# 掉线/被服务器断开：更低更钝的两音
write("connection_lost.wav", notes([(392.00, 0.13, 0.00, 0.18), (261.63, 0.22, 0.11, 0.16)]))
# 他人进入当前频道：单高音，轻
write("neutral_switched_tocurrentchannel.wav", notes([(880.00, 0.075, 0.0, 0.12)]))
# 他人离开当前频道：单中音，更轻
write("neutral_switched_awayfromcurrentchannel.wav", notes([(587.33, 0.095, 0.0, 0.10)]))
