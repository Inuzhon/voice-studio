#:property TargetFramework=net10.0
using System.Diagnostics;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;

// Runs from the repository root. A checkout or an existing data folder is never copied.
if (!OperatingSystem.IsWindows() || !Environment.Is64BitProcess || !File.Exists("crates/voice-inference/model-files.txt"))
    throw new InvalidOperationException("Run in Voice Studio on Windows x64.");
if (args.Any(a => a is not ("--dry-run" or "--native" or "--native-cuda")))
    throw new ArgumentException("Expected [--dry-run] [--native | --native-cuda]");
var cuda = args.Contains("--native-cuda");
var native = cuda || args.Contains("--native");
if (cuda && args.Contains("--native")) throw new ArgumentException("Choose a single package");
var root = Environment.CurrentDirectory;
var version = Regex.Match(File.ReadAllText("Cargo.toml"), @"(?m)^version = ""(\d+\.\d+\.\d+)""").Groups[1].Value;
if (version.Length == 0) throw new InvalidDataException("Cargo version");
string tag = "v" + version;
if (Environment.GetEnvironmentVariable("GITHUB_REF_TYPE") == "tag" && Environment.GetEnvironmentVariable("GITHUB_REF_NAME") != tag)
    throw new InvalidOperationException("Expected Git tag " + tag);
var variant = cuda ? "-native-cuda" : native ? "-native" : "";
var name = $"Voice-Studio-{tag}-windows-x64{variant}.zip";
var dist = Path.Combine(root,"dist");
var output = Path.Combine(dist,name);
Console.WriteLine(name);
if (args.Contains("--dry-run")) return;
if (Directory.Exists(dist) && File.GetAttributes(dist).HasFlag(FileAttributes.ReparsePoint))
    throw new InvalidOperationException("Unexpected dist link");
Directory.CreateDirectory(dist);
var target = Path.Combine(root,"target", native ? "distribution-native" : "distribution");
var arch = Environment.GetEnvironmentVariable("CUDA_COMPUTE_CAP");
if (cuda && !Regex.IsMatch(arch ?? "", @"^[0-9]{2,3}$"))
    throw new ArgumentException("Set CUDA_COMPUTE_CAP for the target GPU.");
var gpuTarget = target+"-sm"+arch;
Directory.CreateDirectory(target);
var stage = Directory.CreateTempSubdirectory("VoiceStudio-");
var publish = Path.Combine(stage.FullName,"emotion");
var scratch = Path.Combine(stage.FullName,"scratch");
var zip = Path.Combine(stage.FullName,name);
string Map(string from, string to) => $"--remap-path-prefix={from}={to}";
var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
var cargoHome = Path.GetFullPath(Environment.GetEnvironmentVariable("CARGO_HOME") ?? Path.Combine(home,".cargo"));
var flags = string.Join('\u001f',Map(home,"home"),Map(root,"studio"),Map(cargoHome,"cargo"));
void CheckPaths(string path)
{
    var bytes = File.ReadAllBytes(path);
    foreach (var dir in new[]{root,cargoHome,home}.Where(d=>!string.IsNullOrEmpty(d)))
    foreach (var prefix in new[]{dir,dir.Replace('\\','/'),dir.Replace("\\","\\\\")})
        if (bytes.AsSpan().IndexOf(Encoding.UTF8.GetBytes(prefix)) >= 0 ||
            bytes.AsSpan().IndexOf(Encoding.Unicode.GetBytes(prefix)) >= 0)
            throw new InvalidDataException("Local build path in "+Path.GetFileName(path));
}
void Run(string program,params string[] argv)
{
    var psi = new ProcessStartInfo(program) { UseShellExecute=false };
    foreach (string arg in argv) psi.ArgumentList.Add(arg);
    if (program == "cargo") psi.Environment["CARGO_ENCODED_RUSTFLAGS"]=flags;
    // nvcc uses MSVC to expand __FILE__ in device diagnostics, outside rustc.
    if (program == "cargo" && argv.Contains(gpuTarget))
        psi.Environment["CL"] = $"/experimental:deterministic \"/pathmap:{cargoHome}=cargo\" \"/pathmap:{root}=studio\" " + Environment.GetEnvironmentVariable("CL");
    using var p = Process.Start(psi)!;
    p.WaitForExit();
    if (p.ExitCode != 0) throw new InvalidOperationException($"{program} failed ({p.ExitCode})");
}
try
{
    Run("cargo","build","--locked","--release","--target-dir",target,
        "-p","voice-studio","-p","opus-index","-p","voice-pack");
    if (native)
    {
        Run("cargo","build","--locked","--release","--target-dir",target,"-p","voice-inference","--features","native");
        // Restore only the pinned native library. No managed runtime in this ZIP.
        Run("dotnet","restore","scripts/Emotion.cs");
        if (cuda)
            Run("cargo","build","--locked","--release","--target-dir",gpuTarget,"-p","voice-inference","--features","cuda");
    }
    else
    {
        Run("cargo","build","--locked","--release","--target-dir",target,"-p","gigaam-worker","-p","qwen-batch");
        Run("dotnet","publish","scripts/Emotion.cs","-c","Release","-r","win-x64","--self-contained","true","-p:DebugType=None","-o",publish);
    }
    using(var archive=ZipFile.Open(zip,ZipArchiveMode.Create))
    {
        void Add(string path,string entry)
        {
            if (File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint)) throw new InvalidOperationException("Unexpected link: "+entry);
            archive.CreateEntryFromFile(path,entry,CompressionLevel.Optimal);
        }
        foreach(var file in new[]{"voice-studio.exe","opus-index.exe","voice-pack.exe"})
            Add(Path.Combine(target,"release",file),file);
        if (native)
        {
            var nuget = Environment.GetEnvironmentVariable("NUGET_PACKAGES") ??
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),".nuget","packages");
            var ortVersion = Regex.Match(File.ReadAllText("scripts/Emotion.cs"),@"Microsoft\.ML\.OnnxRuntime@(\d+\.\d+\.\d+)").Groups[1].Value;
            if (ortVersion.Length==0) throw new InvalidDataException("ONNX Runtime version");
            var ort = Path.Combine(nuget,"microsoft.ml.onnxruntime",ortVersion);
            Add(Path.Combine(target,"release","voice-inference.exe"),"workers/voice-inference.exe");
            Add(Path.Combine(ort,"runtimes","win-x64","native","onnxruntime.dll"),"workers/onnxruntime.dll");
            foreach(var notice in new[]{"LICENSE","ThirdPartyNotices.txt"})
                Add(Path.Combine(ort,notice),"workers/onnxruntime/"+notice);
            if(cuda) Add(Path.Combine(gpuTarget,"release","voice-inference.exe"),"workers/voice-inference-cuda.exe");
        }
        else
        {
            foreach(var file in new[]{"gigaam-worker.exe","qwen-batch.exe"})
                Add(Path.Combine(target,"release",file),"workers/"+file);
            foreach(var path in Directory.GetFiles(publish))
            {
                var file=Path.GetFileName(path);
                if (file.EndsWith(".dll") || file is "Emotion.exe" or "Emotion.deps.json" or "Emotion.runtimeconfig.json")
                    Add(path,"workers/emotion/"+file);
            }
        }
        Add(".env.example",".env.example");
        Add("Play-Voice.cmd","Play-Voice.cmd");
        var guides = new[]{"portable.md","live.md","vodka.md","team.md","providers.md","inference.md"};
        foreach (var guide in guides)
        {
            var file = Path.Combine("docs",guide);
            if (File.GetAttributes(file).HasFlag(FileAttributes.ReparsePoint)) throw new InvalidOperationException("Unexpected link: "+file);
            var readme = guide == "portable.md";
            var text = Regex.Replace(File.ReadAllText(file), @"\]\(([\w-]+\.md)(?=[#)])", m => {
                var link = m.Groups[1].Value;
                var prefix = guides.Contains(link) ? (readme ? "docs/" : "") :
                    $"https://github.com/Inuzhon/voice-studio/blob/{tag}/docs/";
                return "]("+prefix+link;
            });
            using var writer = new StreamWriter(archive.CreateEntry(readme?"README.md":"docs/"+guide).Open(),new UTF8Encoding(false));
            writer.Write(text);
        }
    }
    ZipFile.ExtractToDirectory(zip,scratch);
    if(File.Exists(Path.Combine(scratch,".env"))) throw new InvalidDataException("Private settings in release");
    foreach(var file in Directory.EnumerateFiles(scratch,"*",SearchOption.AllDirectories)) CheckPaths(file);
    Run(Path.Combine(scratch,"voice-studio.exe"),"--check-package");
    if(native)
    {
        Run(Path.Combine(scratch,"workers","voice-inference.exe"),"--check");
        if(cuda) Run(Path.Combine(scratch,"workers","voice-inference-cuda.exe"),"--check");
    }
    else Run(Path.Combine(scratch,"workers","emotion","Emotion.exe"),"--help");
    using var stream=File.OpenRead(zip);
    var digest=Convert.ToHexString(SHA256.HashData(stream)).ToLowerInvariant();
    stream.Close();
    File.Copy(zip,output,true);
    File.WriteAllText(output+".sha256",$"{digest}  {name}\n",new UTF8Encoding(false));
    Console.WriteLine($"{digest}  {name}");
}
finally
{
    // Only the fresh directory returned by CreateTempSubdirectory belongs to this run.
    if (stage.Parent?.FullName.TrimEnd('\\') == Path.GetTempPath().TrimEnd('\\') && stage.Name.StartsWith("VoiceStudio-",StringComparison.Ordinal))
        stage.Delete(true);
}
