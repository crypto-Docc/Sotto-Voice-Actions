using System;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.IO;

namespace SottoTakes
{
    internal class Tests
    {
        static void Preview(Recorder r, string path)
        {
            var v=(FrameworkElement)r.View.Content;
            var screen=new System.Windows.Controls.Border { Width=450,Height=265,Background=r.View.Background };
            r.View.Content=null;
            screen.Resources=r.View.Resources;
            v.DataContext=null;
            System.Windows.Documents.TextElement.SetForeground(v,r.View.Foreground);
            System.Windows.Documents.TextElement.SetFontFamily(v,r.View.FontFamily);
            System.Windows.Documents.TextElement.SetFontSize(v,14);
            screen.Child=v;
            screen.Measure(new Size(450,265));screen.Arrange(new Rect(0,0,450,265));screen.UpdateLayout();
            var shot=new RenderTargetBitmap(900,530,192,192,PixelFormats.Pbgra32);
            shot.Render(screen);
            var png=new PngBitmapEncoder();
            png.Frames.Add(BitmapFrame.Create(shot));
            using(var f=File.Create(path))png.Save(f);
        }
        [STAThread]
        public static void Main(string[] args)
        {
            TestWave.Main();
            string root=TakeStore.Library(args[0]), design=args[1];
            if(root!=TakeStore.Library(args[0]))throw new Exception("Card changed");
            if(Recorder.Main(new string[0])!=2 || Recorder.Main(new[]{"--unknown"})!=2)throw new Exception("Arguments");
            var d=TakeStore.Folder(root);
            var src=new WaveCapture.Pcm(48000);
            short[] sine=new short[24000];
            for(int i=0;i<sine.Length;i++)sine[i]=(short)(13000*Math.Sin(i*2*Math.PI*440/48000));
            src.Append(sine,sine.Length);
            string a=TakeStore.Save(d,src.ToWave());
            string b=TakeStore.Save(d,src.ToWave());
            if (a==b||!File.Exists(a)||!File.Exists(b)||Directory.GetFiles(d).Length!=2)throw new Exception("Takes");
            string json=Path.Combine(root,"resources.json");
            string text=File.ReadAllText(json);
            foreach(var name in new[]{"..",@"A/B","C:","CON","."}) {
                File.WriteAllText(json,text.Replace("\"Takes\"","\""+name+"\""));
                bool failed=false;
                try{TakeStore.Folder(root);}catch(InvalidDataException){failed=true;}
                if(!failed)throw new Exception("Path");
            }
            File.WriteAllText(json,text);
            Console.WriteLine("PASS synthetic saves and invalid paths");
            new Application();
            var countdown=new Recorder(root,null);
            Preview(countdown,Path.Combine(design,"Take-countdown.png"));
            var active=new Recorder(root,null);
            active.Recording(8.23,0.43f);
            Preview(active,Path.Combine(design,"Take-recording.png"));
            var success=new Recorder(root,null);
            success.Success("Take-20261220-224853-583-ac836f.wav",17.5,0.5f);
            Preview(success,Path.Combine(design,"Take-saved.png"));
            Console.WriteLine("PASS 3 offscreen previews (no recording)");
        }
    }
}
