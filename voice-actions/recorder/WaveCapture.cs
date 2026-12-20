using System;
using System.IO;
using System.Runtime.InteropServices;

namespace SottoTakes
{
    // One owner (the GUI thread). No device callbacks or background writers.
    internal sealed class WaveCapture : IDisposable
    {
        private const uint Mapper = 0xffffffff;
        private const uint BadFormat = 32;
        private const int Done = 1;
        private const int BufferCount = 64;

        [StructLayout(LayoutKind.Sequential, Pack = 2)]
        private struct Format
        {
            public ushort Tag, Channels;
            public uint Rate, BytesPerSecond;
            public ushort BlockAlign, Bits, Extra;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct Header
        {
            public IntPtr Data;
            public uint Length, Recorded;
            public UIntPtr User;
            public uint Flags, Loops;
            public IntPtr Next;
            public UIntPtr Reserved;
        }

        private static readonly uint HeaderSize = (uint)Marshal.SizeOf(typeof(Header));
        private static readonly int LengthOffset = Marshal.OffsetOf(typeof(Header), "Length").ToInt32();
        private static readonly int FlagsOffset = Marshal.OffsetOf(typeof(Header), "Flags").ToInt32();
        private static readonly int RecordedOffset = Marshal.OffsetOf(typeof(Header), "Recorded").ToInt32();

        [DllImport("winmm.dll", ExactSpelling = true)]
        private static extern uint waveInOpen(out IntPtr handle, uint device, ref Format format,
            IntPtr callback, IntPtr instance, uint flags);
        [DllImport("winmm.dll", ExactSpelling = true)]
        private static extern uint waveInPrepareHeader(IntPtr handle, IntPtr header, uint size);
        [DllImport("winmm.dll", ExactSpelling = true)]
        private static extern uint waveInUnprepareHeader(IntPtr handle, IntPtr header, uint size);
        [DllImport("winmm.dll", ExactSpelling = true)]
        private static extern uint waveInAddBuffer(IntPtr handle, IntPtr header, uint size);
        [DllImport("winmm.dll", ExactSpelling = true)]
        private static extern uint waveInStart(IntPtr handle);
        [DllImport("winmm.dll", ExactSpelling = true)]
        private static extern uint waveInStop(IntPtr handle);
        [DllImport("winmm.dll", ExactSpelling = true)]
        private static extern uint waveInReset(IntPtr handle);
        [DllImport("winmm.dll", ExactSpelling = true)]
        private static extern uint waveInClose(IntPtr handle);

        // Shared by the native input and the device-free encoder tests.
        internal sealed class Pcm
        {
            private readonly int rate;
            private readonly short[] samples;
            private int used;

            internal Pcm(int sampleRate)
            {
                if (sampleRate != 48000 && sampleRate != 44100)
                    throw new ArgumentOutOfRangeException("sampleRate");
                rate = sampleRate;
                samples = new short[rate * 60];
            }

            internal double Seconds { get { return (double)used / rate; } }
            internal int Remaining { get { return samples.Length - used; } }

            internal float Append(short[] input, int count)
            {
                if (count < 0 || count > input.Length)
                    throw new ArgumentOutOfRangeException("count");
                count = Math.Min(count, Remaining);
                int peak = 0;
                for (int i = 0; i < count; i++)
                    peak = Math.Max(peak, Math.Abs((int)input[i]));
                Array.Copy(input, 0, samples, used, count);
                used += count;
                return peak / 32768f;
            }

            internal byte[] ToWave()
            {
                int bytes = used * 2;
                byte[] result = new byte[44 + bytes];
                using (var writer = new BinaryWriter(new MemoryStream(result)))
                {
                    writer.Write(0x46464952); // RIFF
                    writer.Write(36 + bytes);
                    writer.Write(0x45564157); // WAVE
                    writer.Write(0x20746d66); // fmt
                    writer.Write(16);
                    writer.Write((ushort)1); // PCM
                    writer.Write((ushort)1); // mono
                    writer.Write(rate);
                    writer.Write(rate * 2);
                    writer.Write((ushort)2);
                    writer.Write((ushort)16);
                    writer.Write(0x61746164); // data
                    writer.Write(bytes);
                }
                Buffer.BlockCopy(samples, 0, result, 44, bytes);
                return result;
            }
        }

        private struct Slot
        {
            public IntPtr Address, Data;
            public int Capacity;
            public bool Prepared;
        }

        private readonly Slot[] slots = new Slot[BufferCount];
        private IntPtr device;
        private int head, queued, queuedSamples;
        private short[] block;
        private Pcm pcm;
        private bool disposed;
        public float Peak { get; private set; }
        public byte[] Partial { get; private set; }
        public double Seconds { get { return pcm == null ? 0 : pcm.Seconds; } }

        public WaveCapture() { }

        private static void Check(uint result, string operation)
        {
            if (result != 0)
                throw new InvalidOperationException(operation + " (MMRESULT " + result + ")");
        }

        private uint Open(int rate)
        {
            Format format = new Format {
                Tag = 1, Channels = 1, Rate = (uint)rate,
                BytesPerSecond = (uint)(rate * 2), BlockAlign = 2, Bits = 16
            };
            IntPtr handle;
            uint result = waveInOpen(out handle, Mapper, ref format, IntPtr.Zero, IntPtr.Zero, 0);
            if (result == 0)
                device = handle;
            return result;
        }

        public void Start()
        {
            if (disposed) throw new ObjectDisposedException("WaveCapture");
            Partial = null;
            if (pcm != null || device != IntPtr.Zero)
                throw new InvalidOperationException("Capture already started or device still busy.");
            try
            {
                int rate = 48000;
                uint result = Open(rate);
                if (result == BadFormat)
                {
                    rate = 44100;
                    result = Open(rate);
                }
                Check(result, "waveInOpen");
                pcm = new Pcm(rate);
                block = new short[rate / 50]; // 20 ms, exactly 3000 blocks per minute
                head = queued = queuedSamples = 0;
                Peak = 0;
                for (int i = 0; i < slots.Length; i++)
                {
                    slots[i].Data = Marshal.AllocHGlobal(block.Length * 2);
                    slots[i].Address = Marshal.AllocHGlobal((int)HeaderSize);
                    Header header = new Header {
                        Data = slots[i].Data, Length = (uint)(block.Length * 2)
                    };
                    Marshal.StructureToPtr(header, slots[i].Address, false);
                    Check(waveInPrepareHeader(device, slots[i].Address, HeaderSize), "waveInPrepareHeader");
                    slots[i].Prepared = true;
                    Enqueue();
                }
                Check(waveInStart(device), "waveInStart");
            }
            catch
            {
                Abort();
                throw;
            }
        }

        private void Enqueue()
        {
            // Budget all pending samples even if the GUI timer stops running.
            int count = Math.Min(block.Length, pcm.Remaining - queuedSamples);
            if (count <= 0) return;
            int index = (head + queued) % slots.Length;
            IntPtr address = slots[index].Address;
            slots[index].Capacity = count;
            Marshal.WriteInt32(address, LengthOffset, count * 2);
            Marshal.WriteInt32(address, RecordedOffset, 0);
            Check(waveInAddBuffer(device, address, HeaderSize), "waveInAddBuffer");
            queued++;
            queuedSamples += count;
        }

        private void Drain(bool stopping)
        {
            Peak = 0;
            int ready = queued;
            while (ready-- > 0)
            {
                int index = head;
                Slot slot = slots[index];
                if ((Marshal.ReadInt32(slot.Address, FlagsOffset) & Done) == 0)
                {
                    if (stopping) throw new InvalidOperationException("Input buffer not returned.");
                    break;
                }
                int bytes = Marshal.ReadInt32(slot.Address, RecordedOffset);
                if (bytes < 0 || bytes > slot.Capacity * 2 || (bytes & 1) != 0 || (!stopping && bytes == 0))
                    throw new InvalidOperationException("Invalid PCM buffer length.");
                Marshal.Copy(slot.Data, block, 0, bytes / 2);
                Peak = Math.Max(Peak, pcm.Append(block, bytes / 2));
                head = (head + 1) % slots.Length;
                queued--;
                queuedSamples -= slot.Capacity;
                if (!stopping) Enqueue();
            }
        }

        public void Poll()
        {
            if (disposed || pcm == null || device == IntPtr.Zero) return;
            try
            {
                Drain(false);
                if (queued == 0)
                    Check(CloseDevice(), "waveInClose");
            }
            catch
            {
                if (pcm != null && pcm.Seconds >= 0.1) Partial = pcm.ToWave();
                Abort();
                throw;
            }
        }

        public byte[] Stop()
        {
            if (disposed) throw new ObjectDisposedException("WaveCapture");
            if (pcm == null) throw new InvalidOperationException("Capture has not started.");
            try
            {
                if (device != IntPtr.Zero)
                {
                    Check(waveInStop(device), "waveInStop");
                    Check(waveInReset(device), "waveInReset");
                    Drain(true);
                    Check(CloseDevice(), "waveInClose");
                }
                return pcm.ToWave();
            }
            catch
            {
                if (pcm.Seconds >= 0.1) Partial = pcm.ToWave();
                throw;
            }
            finally
            {
                Abort();
            }
        }

        // A failed reset or unprepare can leave driver-owned memory. Keep it
        // allocated for a later cleanup attempt until the driver releases it.
        private uint CloseDevice()
        {
            if (device == IntPtr.Zero) return 0;
            uint failure = 0;
            for (int i = 0; i < slots.Length; i++)
            {
                if (slots[i].Prepared)
                {
                    uint result = waveInUnprepareHeader(device, slots[i].Address, HeaderSize);
                    if (result != 0)
                    {
                        failure = result;
                        continue;
                    }
                }
                Marshal.FreeHGlobal(slots[i].Address);
                Marshal.FreeHGlobal(slots[i].Data);
                slots[i] = new Slot();
            }
            if (failure != 0) return failure;
            uint close = waveInClose(device);
            if (close == 0) device = IntPtr.Zero;
            return close;
        }

        private void Abort()
        {
            if (device != IntPtr.Zero)
            {
                if (waveInReset(device) != 0) waveInStop(device);
                CloseDevice();
            }
            if (block != null) Array.Clear(block, 0, block.Length);
            pcm = null;
            block = null;
            Peak = 0;
        }

        public void Dispose()
        {
            disposed = true;
            Abort();
            if (device == IntPtr.Zero) GC.SuppressFinalize(this);
        }

        ~WaveCapture()
        {
            if (device != IntPtr.Zero) Abort();
        }
    }
}
