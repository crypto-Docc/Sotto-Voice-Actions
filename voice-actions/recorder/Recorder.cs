using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Threading;

namespace SottoTakes
{
    internal sealed class Recorder
    {
        internal readonly Window View;
        readonly TextBlock title, time, hint, file;
        readonly Panel meter;
        readonly Button action, folder;
        readonly DispatcherTimer timer = new DispatcherTimer {Interval = TimeSpan.FromMilliseconds(35)};
        readonly Stopwatch clock = new Stopwatch();
        readonly Mutex gate;
        readonly string root;
        string destination, saved;
        WaveCapture input;
        byte[] pending;
        float peak, maximum;
        double duration, lastSamples, lastProgress;
        bool ownsGate, done, incomplete;
        static SolidColorBrush Brush(string color) {
            var value = new SolidColorBrush((Color)ColorConverter.ConvertFromString(color));
            value.Freeze();
            return value;
        }
        static readonly SolidColorBrush Quiet = Brush("#302F3A"), Signal = Brush("#33C88B"), Hot = Brush("#F87171");
        internal Recorder(string baseFolder, Mutex ownership)
        {
            root=baseFolder; gate=ownership; ownsGate=ownership!=null;
            using(var xml=Assembly.GetExecutingAssembly().GetManifestResourceStream("TakeWindow.xaml"))
                View=(Window)XamlReader.Load(xml);
            title=(TextBlock)View.FindName("TitleText"); time=(TextBlock)View.FindName("Time");
            hint=(TextBlock)View.FindName("Hint"); file=(TextBlock)View.FindName("File");
            action=(Button)View.FindName("Action"); folder=(Button)View.FindName("Folder");
            meter=(Panel)View.FindName("Meter");
            for(int i=0;i<52;i++) meter.Children.Add(new Border {
                CornerRadius=new CornerRadius(2),Background=Quiet,Margin=new Thickness(1.5,1,1.5,1)
            });
            action.Click+=delegate { Act(); };
            file.MouseMove+=delegate(object sender, MouseEventArgs e) {
                if(e.LeftButton==MouseButtonState.Pressed && saved!=null && File.Exists(saved))
                    DragDrop.DoDragDrop(file,new DataObject(DataFormats.FileDrop,new[]{saved}),DragDropEffects.Copy);
            };
            folder.Click+=delegate {
                try {
                    if(saved!=null && File.Exists(saved))
                        Process.Start("explorer.exe", "/select,\""+saved+"\"");
                    else hint.Text="Файл перемещён или удалён.";
                } catch { hint.Text=destination; }
            };
            View.Closed+=delegate { if(gate!=null)gate.Dispose(); };
            View.Closing+=delegate(object sender,System.ComponentModel.CancelEventArgs e) {
                if(input!=null) { e.Cancel=true; Finish(); return; }
                if(pending!=null && MessageBox.Show(View, "Закрыть без сохранения дубля?", "Дубль не сохранён",
                    MessageBoxButton.YesNo,MessageBoxImage.Warning,MessageBoxResult.No)!=MessageBoxResult.Yes) {
                    e.Cancel=true; return;
                }
                timer.Stop(); ReleaseGate();
            };
            View.PreviewKeyDown+=delegate(object sender,KeyEventArgs e){
                if(e.Key==Key.Escape && !e.IsRepeat) {e.Handled=true; if(input!=null) Finish(); else View.Close();}
            };
            timer.Tick+=delegate { Tick(); };
        }
        void ReleaseGate() { if(ownsGate){gate.ReleaseMutex();gate.Dispose();ownsGate=false;} }
        internal void Begin()
        {
            if(!ownsGate || done || timer.IsEnabled) return;
            try {destination=TakeStore.Folder(root);}
            catch {Fail("Проверьте карточку FL Studio в resources.json и доступ к папке дублей.");return;}
            View.ContentRendered+=delegate {
                if(!done && !clock.IsRunning){clock.Start();timer.Start();}
            };
        }
        void Act()
        {
            if(input!=null) Finish();
            else if(pending!=null) Save();
            else View.Close();
        }
        internal void Recording(double seconds,float level)
        {
            title.Text="Идёт запись"; time.Foreground=Hot;
            time.Text=TimeSpan.FromSeconds(seconds).ToString(@"mm\:ss");
            hint.Text="Говорите или напевайте. Паузы сохранятся. Через 60 секунд запись завершится автоматически.";
            action.Content="Стоп и сохранить"; action.Background=Brush("#B73146");
            int lit=(int)Math.Ceiling(Math.Sqrt(level)*meter.Children.Count);
            for(int i=0;i<meter.Children.Count;i++)
                ((Border)meter.Children[i]).Background=i>=lit?Quiet:(i>=49?Hot:Signal);
        }
        void Tick()
        {
            if(done) return;
            double elapsed=clock.Elapsed.TotalSeconds;
            if(input==null) {
                if(elapsed<3) {time.Text="00:0"+Math.Ceiling(3-elapsed);return;}
                if(elapsed>5 || !View.IsVisible || View.WindowState==WindowState.Minimized) {Fail("Запись отменена. Откройте рекордер заново.");return;}
                try {input=new WaveCapture();input.Start();clock.Restart();Recording(0,0);}
                catch {Fail("Проверьте микрофон Windows и доступ к нему. Устройство может быть занято.");}
                return;
            }
            try {
                input.Poll();
                if(input.Seconds>lastSamples){lastSamples=input.Seconds;lastProgress=elapsed;}
                if(elapsed-input.Seconds>1.2 || elapsed-lastProgress>2) incomplete=true;
                if(elapsed>=60 || input.Seconds>=60 || elapsed-lastProgress>2) {Finish();return;}
                maximum=Math.Max(maximum,input.Peak); peak=Math.Max(peak*0.87f,input.Peak);
                Recording(input.Seconds,peak);
            } catch {Recover();}
        }
        void Recover()
        {
            pending=input.Partial;
            if(pending==null) {Fail("Микрофон недоступен. Проверьте подключение и повторите запись.");return;}
            incomplete=true;
            End();duration=(pending.Length-44)/(2.0*BitConverter.ToInt32(pending,24));Save();
        }
        void End()
        {
            done=true;timer.Stop();clock.Stop();
            if(input!=null) {input.Dispose();input=null;}
            ReleaseGate();View.Topmost=false;meter.Visibility=Visibility.Collapsed;
            action.Background=Brush("#3463D8");action.Content="Закрыть";
        }
        void Fail(string message)
        {
            End();title.Text="Запись не сохранена";time.Text="";hint.Text=message;
        }
        void Finish()
        {
            timer.Stop();
            try {pending=input.Stop();}
            catch {Recover();return;}
            End();
            int rate=BitConverter.ToInt32(pending,24);
            duration=(pending.Length-44)/(2.0*rate);
            if(duration<0.1) {pending=null;Fail("Слишком короткий дубль. Попробуйте ещё раз.");return;}
            Save();
        }
        void Save()
        {
            try {
                if(TakeStore.Folder(root)!=destination) throw new IOException();
                saved=TakeStore.Save(destination,pending);
                pending=null;
            } catch {
                title.Text="Ошибка сохранения"; time.Text=""; action.Content="Повторить сохранение";
                hint.Text="Дубль пока в памяти. Проверьте место на диске и доступ к папке.";return;
            }
            Success(saved,duration,maximum);
        }
        internal void Success(string name,double seconds,float max)
        {
            End();title.Text="Дубль сохранён";time.Foreground=Signal;
            time.Text=TimeSpan.FromSeconds(seconds).ToString(@"mm\:ss");
            file.Text=Path.GetFileName(name);file.ToolTip=name;file.Visibility=Visibility.Visible;
            folder.Visibility=Visibility.Visible;
            hint.Text=max<0.003f?"Сигнал очень тихий. Проверьте дубль перед вставкой.":"Перетащите имя файла в Playlist FL Studio или откройте папку с записью.";
            if(incomplete){title.Text="Дубль с пропусками";hint.Text="Запись прерывалась. Проверьте сохранённый звук перед вставкой.";}
        }
        [STAThread]
        public static int Main(string[] args)
        {
            // The only recording entry point is the explicit record action.
            if(args.Length!=1 || args[0]!="--record") return 2;
            bool owner;
            using(var mutex=new Mutex(true,@"Local\SottoTakes-FLStudio",out owner)){
                if(!owner) {MessageBox.Show("Один дубль уже записывается. Остановите его в открытом окне.", "Запись звука");return 3;}
                var app=new Application();
                string library;
                try {library=TakeStore.Library(AppDomain.CurrentDomain.BaseDirectory);}
                catch {MessageBox.Show("Не удалось открыть папку записей Sotto.","Запись звука");return 4;}
                var window=new Recorder(library,mutex);
                window.Begin();return app.Run(window.View);
            }
        }
    }
}
