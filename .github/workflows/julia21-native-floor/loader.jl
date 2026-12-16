using Pkg.Artifacts
using SHA
using TOML
using Random

# Loader-only evidence for the disposable Julia artifact.
#
# Resolves the exact library through Pkg.Artifacts in a clean project, verifies
# its digest and recorded identity metadata, exercises missing/wrong-artifact
# refusals, then returns the clean project to its retained state and proves the
# working binding still resolves. No dlopen happens here.
#
# Usage:
#   loader.jl --binding FILE --project DIR --platform PLATFORM --expected-sha H \
#       [--base-url URL] --out RECEIPT

function parse_args(args)
    opts = Dict{String,String}()
    i = 1
    while i <= length(args)
        key = args[i]
        startswith(key, "--") || error("unexpected argument: $key")
        i += 1
        i <= length(args) || error("missing value for $key")
        opts[String(key[3:end])] = args[i]
        i += 1
    end
    for k in ("binding", "project", "platform", "expected-sha", "out")
        haskey(opts, k) || error("missing --$k")
    end
    return opts
end

function dir_state(dir)
    state = Dict{String,String}()
    isdir(dir) || return state
    for entry in sort(readdir(dir))
        path = joinpath(dir, entry)
        isfile(path) && (state[entry] = bytes2hex(open(sha256, path)))
    end
    return state
end

function capture(f)
    try
        f()
        return (ok=true, detail="unexpected success")
    catch err
        return (ok=false, detail=sprint(showerror, err))
    end
end

function resolve(name, toml; platform)
    parts = String.(split(platform, "-"))
    length(parts) >= 3 || error("unsupported platform triplet: $platform")
    p = Base.BinaryPlatforms.Platform(parts[1], parts[2]; libc=parts[3])
    ensure_artifact_installed(name, toml; platform=p)
end

opts = parse_args(ARGS)
binding = abspath(opts["binding"])
project = abspath(opts["project"])
platform = opts["platform"]
expected = opts["expected-sha"]

occursin(r"\A[0-9a-f]{64}\z", expected) || error("expected sha must be lowercase hex")
isfile(binding) || error("missing binding: $binding")
isdir(project) || error("missing project: $project")

baseline = dir_state(project)
binding_in_project = joinpath(project, "Artifacts.toml")

# Working binding resolves and verifies.
cp(binding, binding_in_project; force=true)
active_state = dir_state(project)
active_state != baseline || error("installing the binding changed nothing")
dir = resolve("fhcore", binding_in_project; platform)
lib = joinpath(dir, "libfhcore.so")
isfile(lib) || error("resolved artifact has no libfhcore.so")
digest = bytes2hex(open(sha256, lib))
digest == expected || error("resolved digest mismatch: $digest")
prov_path = joinpath(dir, "PROVENANCE.toml")
isfile(prov_path) || error("resolved artifact has no PROVENANCE.toml")
prov = TOML.parsefile(prov_path)
tree_hash = basename(String(dir))

# Missing artifact refusal.
missing = capture() do
    resolve("fhcore-absent", binding_in_project; platform)
end
missing.ok && error("missing artifact unexpectedly resolved")

# Wrong artifact refusal: a corrupt tarball presented under the correct pin.
wrong_dir = mktempdir()
corrupt_lib = joinpath(wrong_dir, "libfhcore.so")
cp(lib, corrupt_lib)
bytes = read(corrupt_lib)
bytes[1] = xor(bytes[1], 0x01)
write(corrupt_lib, bytes)
wrong_tar = joinpath(wrong_dir, "corrupt-$(randstring(8)).tar.gz")
run(`tar -czf $wrong_tar -C $wrong_dir libfhcore.so`)
pinned_sha = TOML.parsefile(binding)["fhcore"]["download"][1]["sha256"]
base_url = get(opts, "base-url", "")
if !isempty(base_url)
    serve_name = basename(wrong_tar)
    cp(wrong_tar, joinpath(dirname(abspath(binding)), serve_name); force=true)
    wrong_url = base_url * "/" * serve_name
else
    wrong_url = "file://" * wrong_tar
end
wrong_toml = joinpath(wrong_dir, "Artifacts.toml")
open(wrong_toml, "w") do io
    println(io, "[fhcore]")
    println(io, "git-tree-sha1 = \"0000000000000000000000000000000000000000\"")
    println(io, "lazy = true")
    println(io, "download = [{url = \"$(wrong_url)\", sha256 = \"$(pinned_sha)\"}]")
end
wrong = capture() do
    resolve("fhcore", wrong_toml; platform)
end
wrong.ok && error("corrupt artifact unexpectedly resolved")

# Refusal probes must not have disturbed the active project.
dir_state(project) == active_state || error("refusal probes modified the project")

# Rollback to the retained configuration, then prove it resolves again.
rm(binding_in_project; force=true)
restored = dir_state(project)
restored == baseline || error("rollback did not restore the project")
cp(binding, binding_in_project; force=true)
redir = resolve("fhcore", binding_in_project; platform)
rlib = joinpath(redir, "libfhcore.so")
rdigest = bytes2hex(open(sha256, rlib))
rdigest == expected || error("retained binding no longer resolves the exact library")

host_libc = try
    strip(readchomp(`getconf GNU_LIBC_VERSION`))
catch
    "unavailable"
end

receipt = Dict{String,Any}(
    "artifact_tree_hash" => tree_hash,
    "library_sha256" => digest,
    "expected_library_sha256" => expected,
    "resolved_dir" => realpath(dir),
    "resolved_library" => realpath(lib),
    "retained_resolved_library" => realpath(rlib),
    "source_revision" => prov["source_revision"],
    "engine" => prov["engine"],
    "abi" => prov["abi"],
    "bundle" => prov["bundle"],
    "bundle_manifest_sha256" => prov["bundle_manifest_sha256"],
    "target_triplet" => prov["target_triplet"],
    "header_sha256" => prov["header_sha256"],
    "host_os" => String(Sys.KERNEL),
    "host_arch" => String(Sys.ARCH),
    "host_machine" => Sys.MACHINE,
    "host_libc" => host_libc,
    "julia" => string(VERSION),
    "platform_argument" => platform,
    "project_baseline_files" => sort(collect(keys(baseline))),
    "missing_artifact_refused" => !missing.ok,
    "missing_artifact_error" => missing.detail,
    "wrong_artifact_refused" => !wrong.ok,
    "wrong_artifact_error" => wrong.detail,
    "rollback_restored_baseline" => true,
    "retained_binding_resolves" => true)

open(opts["out"], "w") do io
    TOML.print(io, receipt; sorted=true)
end
println("resolved_library=", realpath(lib))
println("library_sha256=", digest)
println("missing_artifact_refused=", !missing.ok)
println("wrong_artifact_refused=", !wrong.ok)
println("rollback_restored_baseline=true")
println("retained_binding_resolves=true")
println("LOADER OK")
