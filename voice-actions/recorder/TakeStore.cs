using System;
using System.IO;
using System.Text;
using System.Web.Script.Serialization;

namespace SottoTakes
{
    internal static class TakeStore
    {
        public sealed class Card { public string folder { get; set; } public string takes { get; set; } }
        public sealed class Catalog {
            public int version { get; set; }
            public System.Collections.Generic.Dictionary<string, Card> resources { get; set; }
        }
        static string Child(string root, string name)
        {
            if (String.IsNullOrWhiteSpace(name) || name.Length > 60 || name.Trim() != name ||
                name.EndsWith(".") || name.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0 ||
                System.Text.RegularExpressions.Regex.IsMatch(name, @"^(con|nul|prn|aux|com\d|lpt\d)(\.|$)",
                    System.Text.RegularExpressions.RegexOptions.IgnoreCase)) throw new InvalidDataException();
            string path = Path.Combine(root, name);
            Directory.CreateDirectory(path);
            Check(path);
            return path;
        }
        static void Check(string path)
        {
            if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0) throw new InvalidDataException();
        }
        public static string Library(string app)
        {
            Check(app);
            string root=Child(Child(app,"data"),"Skydive");
            string config=Path.Combine(root,"resources.json");
            if(!File.Exists(config)) {
                string template=Path.Combine(app,"resources-default.json");
                Check(template);
                File.Copy(template,config,false);
            }
            return root;
        }
        public static string Folder(string root)
        {
            Check(root);
            string file = Path.Combine(root, "resources.json");
            Check(file);
            if (new FileInfo(file).Length > 65536) throw new InvalidDataException();
            Catalog data = new JavaScriptSerializer().Deserialize<Catalog>(File.ReadAllText(file, Encoding.UTF8));
            Card card;
            if (data == null || data.version != 1 || data.resources == null ||
                !data.resources.TryGetValue("fl-studio", out card) || card == null) throw new InvalidDataException();
            return Child(Child(root, card.folder), card.takes);
        }
        public static string Save(string directory, byte[] wave)
        {
            if (wave == null || wave.Length <= 44 || wave.Length > 5760044 ||
                BitConverter.ToInt32(wave, 40) != wave.Length - 44) throw new InvalidDataException();
            Check(directory);
            string file = Path.Combine(directory, "Take-" + DateTime.Now.ToString("yyyyMMdd-HHmmss-fff") +
                "-" + Guid.NewGuid().ToString("N").Substring(0, 6) + ".wav");
            string part = file + ".part";
            using (var stream = new FileStream(part, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                stream.Write(wave, 0, wave.Length);
                stream.Flush(true);
            }
            File.Move(part, file);
            if (new FileInfo(file).Length != wave.Length) throw new IOException();
            return file;
        }
    }
}
