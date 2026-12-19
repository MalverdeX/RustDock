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

    [STAThread]
    static int Main(string[] args) {
        bool check = args.Length == 1 && args[0] == "--check";
        try {
            string dir = check ? Path.Combine(Path.GetTempPath(),Name+"-test-"+Guid.NewGuid().ToString("N"))
                : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),Name);
            if (!check && MessageBox.Show("¿Instalar o actualizar "+Name+" para tu usuario?\n\n"+dir+
                "\n\nCierra la aplicación antes de actualizar. Se conservarán tus ajustes.\n\n"+Features,
                Name,MessageBoxButtons.YesNo,MessageBoxIcon.Question) != DialogResult.Yes) return 0;
            Directory.CreateDirectory(dir);
            var assembly = Assembly.GetExecutingAssembly();
            foreach (string file in assembly.GetManifestResourceNames()) {
                if (Path.GetFileName(file)!=file) throw new InvalidDataException(file);
                string path = Path.Combine(dir,file);
                if (File.Exists(path)) {
                    using (File.Open(path,FileMode.Open,FileAccess.ReadWrite,FileShare.None)) {}
                }
            }
            foreach (string file in assembly.GetManifestResourceNames()) {
                string path=Path.Combine(dir,file);
                string tmp=path+"."+Guid.NewGuid().ToString("N");
                using (Stream input=assembly.GetManifestResourceStream(file))
                using (var output=new FileStream(tmp,FileMode.CreateNew,FileAccess.Write)) input.CopyTo(output);
                if (File.Exists(path)) File.Replace(tmp,path,null); else File.Move(tmp,path);
            }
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
