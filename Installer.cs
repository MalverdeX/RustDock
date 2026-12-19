using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Windows.Forms;

internal static class Installer {
#if RustDock
    const string Name = "RustDock";
    const string Features = "Al abrir el dock, la barra de tareas se ocultará. Vuelve a mostrarla desde el menú del dock o sal de RustDock.";
#else
    const string Name = "RustWall";
    const string Features = "Abre la biblioteca y elige tus propios MP4. El inicio automático se activa desde el panel.";
#endif
    static void Shortcut(string link, string target, string folder, string args) {
        Directory.CreateDirectory(Path.GetDirectoryName(link));
        dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
        dynamic shortcut = shell.CreateShortcut(link);
        shortcut.TargetPath = Path.Combine(folder,target);
        shortcut.Arguments = args;
        shortcut.WorkingDirectory = folder;
        shortcut.IconLocation = Path.Combine(folder,Name+".ico") + ",0";
        shortcut.Save();
    }

    static Process[] Running(string dir,string name) {
        var matches=new System.Collections.Generic.List<Process>();
        foreach(var p in Process.GetProcessesByName(name)) {
            try {
                if(String.Equals(p.MainModule.FileName,Path.Combine(dir,name+".exe"),StringComparison.OrdinalIgnoreCase))matches.Add(p);
            } catch(System.ComponentModel.Win32Exception){} catch(InvalidOperationException){}
        }
        return matches.ToArray();
    }
    static void Start(string dir,string name,string args){
        Process.Start(new ProcessStartInfo(Path.Combine(dir,name+".exe"),args){WorkingDirectory=dir,UseShellExecute=false});
    }
    static void Wait(Process[] apps){
        foreach(var p in apps)if(!p.WaitForExit(8000))throw new IOException("La aplicación sigue abierta.");
    }
    static void CopyFiles(string dir){
        var backup=new System.Collections.Generic.List<Tuple<string,string>>();
        var id=Guid.NewGuid().ToString("N");
        bool done=false;
        var assembly=Assembly.GetExecutingAssembly();
        try {
            foreach(string file in assembly.GetManifestResourceNames()){
                if(Path.GetFileName(file)!=file)throw new InvalidDataException(file);
                string path=Path.Combine(dir,file);
                using(Stream input=assembly.GetManifestResourceStream(file))
                using(var output=new FileStream(path+"."+id,FileMode.CreateNew,FileAccess.Write))input.CopyTo(output);
            }
            foreach(string file in assembly.GetManifestResourceNames()){
                string path=Path.Combine(dir,file),tmp=path+"."+id,old=null;
                if(File.Exists(path)){
                    old=tmp+".bak";
                    File.Replace(tmp,path,old);
                }else File.Move(tmp,path);
                backup.Add(Tuple.Create(path,old));
            }
            done=true;
        }finally{
            backup.Reverse();
            foreach(var item in backup){
                if(!done){
                    if(item.Item2!=null)File.Replace(item.Item2,item.Item1,null);
                    else File.Delete(item.Item1);
                }else if(item.Item2!=null){try{File.Delete(item.Item2);}catch(IOException){}}
            }
            foreach(string file in assembly.GetManifestResourceNames()){
                try{File.Delete(Path.Combine(dir,file)+"."+id);}catch(IOException){}
            }
        }
    }
    static void Upgrade(string dir){
        using(var mutex=new System.Threading.Mutex(false,@"Local\"+Name+".Install."+Environment.UserName)){
            if(!mutex.WaitOne(0))throw new IOException("Ya hay una instalación en curso.");
            try{
                Wait(Running(dir,"Actualizador"));
                var ui=Running(dir,Name);
#if RustWall
                var engines=Running(dir,"RustWallPlayer");
#endif
                try{
#if RustDock
                    if(ui.Length>0)Start(dir,Name,"--exit");
#else
                    foreach(var p in ui)p.CloseMainWindow();
                    Wait(ui);
                    if(engines.Length>0)Start(dir,"RustWallPlayer","--exit");
                    Wait(engines);
#endif
                    Wait(ui);
                    CopyFiles(dir);
                    File.WriteAllText(Path.Combine(dir,"update-version.txt"),"");
                }finally{
#if RustWall
                    if(engines.Length>0 && Running(dir,"RustWallPlayer").Length==0)Start(dir,"RustWallPlayer","");
#endif
                    if(ui.Length>0 && Running(dir,Name).Length==0)Start(dir,Name,"");
                }
            }finally{mutex.ReleaseMutex();}
        }
    }
    [STAThread]
    static int Main(string[] args) {
        bool check = args.Length == 1 && args[0] == "--check";
        try {
            string dir = check ? Path.Combine(Path.GetTempPath(),Name+"-test-"+Guid.NewGuid().ToString("N"))
                : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),Name);
            if(args.Length==1 && args[0]=="--upgrade"){
                Upgrade(dir);return 0;
            }
            if (!check && MessageBox.Show("¿Instalar o actualizar "+Name+" para tu usuario?\n\n"+dir+
                "\n\nCierra la aplicación antes de actualizar. Se conservarán tus ajustes.\n\n"+Features,
                Name,MessageBoxButtons.YesNo,MessageBoxIcon.Question) != DialogResult.Yes) return 0;
            Directory.CreateDirectory(dir);
            CopyFiles(dir);
            string start = check ? dir : Environment.GetFolderPath(Environment.SpecialFolder.Programs);
            Shortcut(Path.Combine(start,Name+".lnk"),Name+".exe",dir,"");
#if RustWall
            Shortcut(Path.Combine(dir,"Inicio.lnk"),"RustWallPlayer.exe",dir,"--startup");
#endif
            if (check) {
                if (!File.Exists(Path.Combine(dir,Name+".exe"))) return 2;
                Directory.Delete(dir,true);
                return 0;
            }
            if (MessageBox.Show("Listo. Encontrarás "+Name+" en Inicio.\n\n¿Abrir ahora?",Name,
                MessageBoxButtons.YesNo,MessageBoxIcon.Information)==DialogResult.Yes)
                Process.Start(new ProcessStartInfo(Path.Combine(dir,Name+".exe")){WorkingDirectory=dir});
            return 0;
        } catch (Exception ex) {
            if (!check) MessageBox.Show("Cierra "+Name+" y vuelve a intentarlo.\n\n"+ex.Message,Name,
                MessageBoxButtons.OK,MessageBoxIcon.Warning);
            return 1;
        }
    }
}
