using System;
using System.IO;
using System.Net;
using System.Linq;
using System.Diagnostics;
using System.Drawing;
using System.Windows.Forms;
using System.Threading;
using System.Threading.Tasks;
using System.Security.Cryptography;
using System.Web.Script.Serialization;
using System.Text.RegularExpressions;
using System.Reflection;

internal static class Updates {
#if RustDock
    const string App = "RustDock";
#else
    const string App = "RustWall";
#endif
    const string Repo = "MalverdeX/" + App;
    const string Filename = "Instalar-" + App + ".exe";
    const string Api = "https://api.github.com/repos/" + Repo + "/releases/latest";
    static readonly string Dir = AppDomain.CurrentDomain.BaseDirectory;
    static readonly string State = Path.Combine(Dir,"update-version.txt");
    static readonly string Current = Assembly.GetExecutingAssembly().GetName().Version.ToString(3);
    const int Limit = 64*1024*1024;
    public sealed class Asset {
        public string name { get; set; }
        public string digest { get; set; }
        public long size { get; set; }
        public string browser_download_url { get; set; }
    }
    public sealed class Release {
        public bool draft { get; set; }
        public bool prerelease { get; set; }
        public string tag_name { get; set; }
        public Asset[] assets { get; set; }
    }
    static Stream Open(string url, int limit) {
        Uri uri = new Uri(url);
        for (int i=0; i<5; i++) {
            if (uri.Scheme!="https" || !uri.IsDefaultPort || uri.UserInfo!="" ||
                !new[]{"api.github.com","github.com","release-assets.githubusercontent.com","objects.githubusercontent.com"}.Contains(uri.Host))
                throw new InvalidDataException("Destino de descarga no permitido.");
            var req=(HttpWebRequest)WebRequest.Create(uri);
            req.UserAgent=App+"/"+Current;
            req.AllowAutoRedirect=false;
            req.Timeout=15000;
            req.ReadWriteTimeout=20000;
            req.CachePolicy=new System.Net.Cache.RequestCachePolicy(System.Net.Cache.RequestCacheLevel.NoCacheNoStore);
            using(var response=(HttpWebResponse)req.GetResponse()){
                if ((int)response.StatusCode>=300 && (int)response.StatusCode<400){
                    uri=new Uri(uri,response.Headers["Location"]); continue;
                }
                if(response.StatusCode!=HttpStatusCode.OK || response.ContentLength>limit)
                    throw new InvalidDataException("Respuesta de GitHub no válida.");
                using(var input=response.GetResponseStream()){
                    var data=new MemoryStream();
                    var buf=new byte[65536];
                    int n;
                    while((n=input.Read(buf,0,buf.Length))>0){
                        if(data.Length+n>limit)throw new InvalidDataException("El archivo supera el límite.");
                        data.Write(buf,0,n);
                    }
                    data.Position=0;
                    return data;
                }
            }
        }
        throw new IOException("Demasiadas redirecciones.");
    }
    static Asset Validate(Release r) {
        if(r==null || r.draft || r.prerelease || !Regex.IsMatch(r.tag_name??"", @"\Av[0-9]+\.[0-9]+\.[0-9]+\z"))
            throw new InvalidDataException("No hay una versión estable compatible.");
        Version.Parse(r.tag_name.Substring(1));
        var asset=(r.assets??new Asset[0]).SingleOrDefault(a=>a.name==Filename);
        if(asset==null || asset.size<=0 || asset.size>Limit ||
            asset.browser_download_url!="https://github.com/"+Repo+"/releases/download/"+r.tag_name+"/"+Filename ||
            !Regex.IsMatch(asset.digest??"", @"\Asha256:[0-9a-fA-F]{64}\z"))
            throw new InvalidDataException("Falta el instalador verificado de esta versión.");
        return asset;
    }
    static Release Latest(){
        using(var reader=new StreamReader(Open(Api,1024*1024))){
            var r=new JavaScriptSerializer().Deserialize<Release>(reader.ReadToEnd());
            Validate(r);
            return r;
        }
    }
    static bool Newer(Release r){return Version.Parse(r.tag_name.Substring(1))>Version.Parse(Current);}
    static void Remember(Release r){
        var tmp=State+"."+Guid.NewGuid().ToString("N");
        File.WriteAllText(tmp,Newer(r)?r.tag_name:"");
        if(File.Exists(State))File.Replace(tmp,State,null);else File.Move(tmp,State);
    }
    static void Verify(Stream data,Asset asset){
        using(var sha=SHA256.Create()){
            var hash="sha256:"+BitConverter.ToString(sha.ComputeHash(data)).Replace("-","");
            if(data.Length!=asset.size || !String.Equals(hash,asset.digest,StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("La huella SHA-256 no coincide. Se canceló la actualización.");
            data.Position=0;
        }
    }
    static void Download(Release r,bool apply){
        Asset a=Validate(r);
        using(var data=Open(a.browser_download_url,Limit)){
            Verify(data,a);
            if(!apply)return;
            if(!Newer(r))throw new InvalidOperationException();
            string dir=Path.Combine(Dir,"Updates");
            Directory.CreateDirectory(dir);
            string file=Path.Combine(dir,Guid.NewGuid().ToString("N")+".exe");
            try{
                using(var output=new FileStream(file,FileMode.CreateNew,FileAccess.ReadWrite,FileShare.None)){
                    data.CopyTo(output);output.Flush(true);
                }
                using(var locked=File.Open(file,FileMode.Open,FileAccess.Read,FileShare.Read)){
                    Verify(locked,a);
                    Process.Start(new ProcessStartInfo(file,"--upgrade"){UseShellExecute=false,WorkingDirectory=dir});
                }
            }catch{File.Delete(file);throw;}
        }
    }
    static void Cleanup(){
        var dir=Path.Combine(Dir,"Updates");
        if(!Directory.Exists(dir))return;
        foreach(var file in Directory.GetFiles(dir,"*.exe")){
            Guid id;
            if(Guid.TryParseExact(Path.GetFileNameWithoutExtension(file),"N",out id) &&
                File.GetLastWriteTimeUtc(file)<DateTime.UtcNow.AddHours(-1)){
                try{File.Delete(file);}catch(IOException){}catch(UnauthorizedAccessException){}
            }
        }
    }
    static void Interactive(){
        Application.EnableVisualStyles();
        var form=new Form{Text=App+" · Actualizaciones",ClientSize=new Size(442,222),
            FormBorderStyle=FormBorderStyle.FixedDialog,MaximizeBox=false,MinimizeBox=false,
            StartPosition=FormStartPosition.CenterScreen,BackColor=Color.FromArgb(27,32,40),
            ForeColor=Color.White,Font=new Font("Segoe UI",10),AutoScaleMode=AutoScaleMode.Dpi};
        string icon=Path.Combine(Dir,App+".ico");
        if(File.Exists(icon))form.Icon=new Icon(icon);
        var title=new Label{Left=22,Top=19,Width=406,Height=36,Text=App+"   ·   v"+Current,
            Font=new Font("Segoe UI",15,FontStyle.Bold),ForeColor=Color.FromArgb(122,215,255)};
        var text=new Label{Left=24,Top=62,Width=396,Height=93,Text="Buscando versiones estables en GitHub…"};
        var ok=new Button{Text="Actualizar",Left=260,Top=163,Width=158,Height=38,Visible=false,
            FlatStyle=FlatStyle.Flat,BackColor=Color.FromArgb(75,195,250),ForeColor=Color.Black};
        var close=new Button{Text="Cerrar",Left=134,Top=163,Width=114,Height=38,FlatStyle=FlatStyle.Flat};
        ok.FlatAppearance.BorderSize=0; close.FlatAppearance.BorderColor=Color.DimGray;
        form.Controls.AddRange(new Control[]{title,text,ok,close});
        bool busy=false;
        close.Click+=delegate{form.Close();};
        form.FormClosing+=(s,e)=>{if(busy && e.CloseReason==CloseReason.UserClosing)e.Cancel=true;};
        Release release=null;
        form.Shown+=async delegate{
            try{
                release=await Task.Run(()=>{var result=Latest(); Remember(result);return result;});
                if(form.IsDisposed)return;
                if(!Newer(release)){text.Text="Tienes la versión más reciente disponible para este equipo.";return;}
                text.Text="Disponible "+release.tag_name+" en GitHub.\n\nSe verificará la descarga y se reiniciará "+App+". Tus preferencias se conservarán.";
                ok.Visible=true;close.Text="Más tarde";
            }catch(Exception e){if(!form.IsDisposed)text.Text="No se pudo comprobar la versión. "+e.Message;}
        };
        ok.Click+=async delegate{
            busy=true;ok.Enabled=false;close.Enabled=false;
            text.Text="Descargando y verificando "+release.tag_name+"…";
            try{await Task.Run(()=>Download(release,true));busy=false;form.Close();}
            catch(Exception e){busy=false;ok.Enabled=true;close.Enabled=true;text.Text="No se instaló la actualización. "+e.Message;}
        };
        Application.Run(form);
    }
    [STAThread]
    static int Main(string[] args){
        bool auto=args.Contains("--auto");
        bool test=args.Contains("--verify");
        ServicePointManager.SecurityProtocol=SecurityProtocolType.Tls12;
        try{
            if(test){
                var r=Latest();var asset=Validate(r);Download(r,false);
                try{Verify(new MemoryStream(new byte[]{0}),asset);return 4;}catch(InvalidDataException){}
                r.tag_name="v1.0.0-beta";
                try{Validate(r);return 5;}catch(InvalidDataException){}
                return 0;
            }
            using(var mutex=new Mutex(false,@"Local\"+App+".Updates."+Environment.UserName)){
                if(!mutex.WaitOne(auto?0:15000))return 2;
                try{
                    Cleanup();
                    if(auto){
                        if(File.Exists(State) && File.GetLastWriteTimeUtc(State)>DateTime.UtcNow.AddHours(-12))return 0;
                        Remember(Latest());
                    }else Interactive();
                }finally{mutex.ReleaseMutex();}
            }
            return 0;
        }catch(Exception e){
            if(test)File.WriteAllText("verify-error.txt",e.ToString());
            else if(!auto)MessageBox.Show(e.Message,App);
            return 1;
        }
    }
}
