using System;
using System.Text;

namespace SottoTakes
{
    internal static class TestWave
    {
        private static void Check(bool condition, string name)
        {
            if (!condition) throw new Exception(name);
        }

        private static void Header(byte[] wav, int rate, int samples)
        {
            Check(wav.Length == samples * 2 + 44, "file length");
            Check(Encoding.ASCII.GetString(wav, 0, 4) == "RIFF", "RIFF");
            Check(BitConverter.ToInt32(wav, 4) == wav.Length - 8, "chunk size");
            Check(Encoding.ASCII.GetString(wav, 8, 8) == "WAVEfmt ", "WAVE fmt");
            Check(BitConverter.ToInt32(wav, 16) == 16, "fmt size");
            Check(BitConverter.ToInt16(wav, 20) == 1, "PCM");
            Check(BitConverter.ToInt16(wav, 22) == 1, "mono");
            Check(BitConverter.ToInt32(wav, 24) == rate, "sample rate");
            Check(BitConverter.ToInt32(wav, 28) == rate * 2, "byte rate");
            Check(BitConverter.ToInt16(wav, 32) == 2, "alignment");
            Check(BitConverter.ToInt16(wav, 34) == 16, "bits");
            Check(Encoding.ASCII.GetString(wav, 36, 4) == "data", "data");
            Check(BitConverter.ToInt32(wav, 40) == samples * 2, "data size");
        }

        private static void Verify(int rate)
        {
            var pcm = new WaveCapture.Pcm(rate);
            Header(pcm.ToWave(), rate, 0);
            short[] values = { 0, -1, 1, short.MinValue, short.MaxValue, -3276, 321 };
            Check(pcm.Append(values, values.Length) == 1f, "signed peak");
            Check(pcm.Append(new short[] { -16384, 32767 }, 1) == 0.5f, "partial block");
            Check(pcm.Seconds == 8.0 / rate, "duration");
            byte[] wave = pcm.ToWave();
            Header(wave, rate, 8);
            for (int i = 0; i < values.Length; i++)
                Check(BitConverter.ToInt16(wave, 44 + i * 2) == values[i], "sample order");
            Check(BitConverter.ToInt16(wave, 58) == -16384, "last sample");

            short[] silence = new short[rate / 50];
            while (pcm.Remaining > silence.Length)
                Check(pcm.Append(silence, silence.Length) == 0, "silence");
            int remaining = pcm.Remaining;
            silence[remaining - 1] = 16384;
            silence[remaining] = short.MinValue;
            Check(pcm.Append(silence, silence.Length) == 0.5f, "peak ignores overflow");
            Check(pcm.Append(values, values.Length) == 0f, "full");
            Check(pcm.Remaining == 0 && pcm.Seconds == 60, "60 second limit");
            wave = pcm.ToWave();
            Header(wave, rate, 60 * rate);
            Check(BitConverter.ToInt16(wave, wave.Length - 2) == 16384, "limit boundary");
            Console.WriteLine("PASS PCM16 mono {0} Hz, {1} bytes, 60 s", rate, wave.Length);
        }

        public static void Main()
        {
            Check(IntPtr.Size == 8, "x64");
            Verify(48000);
            Verify(44100);
        }
    }
}
