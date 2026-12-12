#:property TargetFramework=net10.0
using System.Diagnostics;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;

// Runs from the repository root. A checkout or an existing data folder is never copied.
if (!OperatingSystem.IsWindows() || !Environment.Is64BitProcess || !File.Exists("src/model-files.txt"))
    throw new InvalidOperationException("Run in Voice Studio on Windows x64.");
if (args.Length > 1 || args.Length == 1 && args[0] != "--dry-run")
    throw new ArgumentException("Expected --dry-run or no arguments");
var root = Environment.CurrentDirectory;
var version = Regex.Match(File.ReadAllText("Cargo.toml"), @"(?m)^version = ""(\d+\.\d+\.\d+)""").Groups[1].Value;
if (version.Length == 0) throw new InvalidDataException("Cargo version");
string tag = "v" + version;
if (Environment.GetEnvironmentVariable("GITHUB_REF_TYPE") == "tag" && Environment.GetEnvironmentVariable("GITHUB_REF_NAME") != tag)
    throw new InvalidOperationException("Expected Git tag " + tag);
var name = $"Voice-Studio-{tag}-windows-x64.zip";
var dist = Path.Combine(root,"dist");
var output = Path.Combine(dist,name);
Console.WriteLine(name);
if (args.Length == 1) return;
if (Directory.Exists(dist) && File.GetAttributes(dist).HasFlag(FileAttributes.ReparsePoint))
    throw new InvalidOperationException("Unexpected dist link");
Directory.CreateDirectory(dist);
var target = Path.Combine(root,"target","distribution");
Directory.CreateDirectory(target);
var stage = Directory.CreateTempSubdirectory("VoiceStudio-");
var publish = Path.Combine(stage.FullName,"emotion");
var scratch = Path.Combine(stage.FullName,"scratch");
var zip = Path.Combine(stage.FullName,name);
string Map(string from, string to) => $"--remap-path-prefix={from}={to}";
var flags = string.Join('\u001f',Map(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),"home"),
    Map(root,"studio"), Map(Environment.GetEnvironmentVariable("CARGO_HOME") ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),".cargo"),"cargo"));
void Run(string program,params string[] argv)
{
    var psi = new ProcessStartInfo(program) { UseShellExecute=false };
    foreach (string arg in argv) psi.ArgumentList.Add(arg);
    if (program == "cargo") psi.Environment["CARGO_ENCODED_RUSTFLAGS"]=flags;
    using var p = Process.Start(psi)!;
    p.WaitForExit();
    if (p.ExitCode != 0) throw new InvalidOperationException($"{program} failed ({p.ExitCode})");
}
try
{
    Run("cargo","build","--locked","--release","--target-dir",target,"--bin","voice-studio","--bin","opus-index","--bin","voice-pack");
    foreach(var tool in new[]{"gigaam-worker","qwen-batch"})
        Run("cargo","build","--locked","--release","--target-dir",target,"--manifest-path",tool+"/Cargo.toml");
    Run("dotnet","publish","scripts/Emotion.cs","-c","Release","-r","win-x64","--self-contained","true","-p:DebugType=None","-o",publish);
    using(var archive=ZipFile.Open(zip,ZipArchiveMode.Create))
    {
        void Add(string path,string entry)
        {
            if (File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint)) throw new InvalidOperationException("Unexpected link: "+entry);
            archive.CreateEntryFromFile(path,entry,CompressionLevel.Optimal);
        }
        foreach(var file in new[]{"voice-studio.exe","opus-index.exe","voice-pack.exe"})
            Add(Path.Combine(target,"release",file),file);
        foreach(var file in new[]{"gigaam-worker.exe","qwen-batch.exe"})
            Add(Path.Combine(target,"release",file),"workers/"+file);
        foreach(var path in Directory.GetFiles(publish))
        {
            var file=Path.GetFileName(path);
            if (file.EndsWith(".dll") || file is "Emotion.exe" or "Emotion.deps.json" or "Emotion.runtimeconfig.json")
                Add(path,"workers/emotion/"+file);
        }
        foreach(var file in new[]{".env.example","Play-Voice.cmd","docs/portable.md","docs/live.md","docs/team.md","docs/providers.md"})
            Add(file,file=="docs/portable.md"?"README.md":file);
    }
    ZipFile.ExtractToDirectory(zip,scratch);
    if(File.Exists(Path.Combine(scratch,".env"))) throw new InvalidDataException("Private settings in release");
    Run(Path.Combine(scratch,"voice-studio.exe"),"--check-package");
    Run(Path.Combine(scratch,"workers","emotion","Emotion.exe"),"--help");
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
