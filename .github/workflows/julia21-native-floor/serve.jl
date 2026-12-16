using Sockets

# Minimal loopback static file server for artifact resolution.
# Usage: julia serve.jl ROOT_DIR PORT
root = abspath(ARGS[1])
port = parse(Int, ARGS[2])
srv = listen(ip"127.0.0.1", port)
println("serving ", root, " on ", port)
flush(stdout)
while true
    sock = accept(srv)
    @async begin
        try
            line = readline(sock)
            parts = split(line)
            req = length(parts) >= 2 ? parts[2] : "/"
            req = String(split(req, '?')[1])
            # Map the request to a plain filename inside the served root.
            file = joinpath(root, String(split(req, '/')[end]))
            if isfile(file)
                data = read(file)
                write(sock, "HTTP/1.1 200 OK\r\nContent-Length: $(length(data))\r\nConnection: close\r\n\r\n")
                write(sock, data)
            else
                write(sock, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            end
        catch
            try
                write(sock, "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            catch
            end
        finally
            close(sock)
        end
    end
end
