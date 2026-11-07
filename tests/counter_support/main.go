package main

import (
 "context"
 "encoding/json"
 "fmt"
 "os"
 "time"
 bc "github.com/marcuoli/go-versioning/buildcounter"
)
func main() {
 if err := run(); err != nil { fmt.Fprintln(os.Stderr,err); os.Exit(1) }
}
func run() error {
 ctx,cancel:=context.WithTimeout(context.Background(),30*time.Second); defer cancel()
 op,path:=os.Args[1],os.Args[2]
 var s *bc.Store; var err error
 if op=="init" { s,err=bc.Initialize(ctx,path,"fixture-app") } else if op=="init-at" { s,err=bc.InitializeAt(ctx,path,"fixture-app",os.Args[3]) } else { s,err=bc.Open(path,"fixture-app") }
 if err!=nil { return err }
 var out any
 switch op {
 case "reserve": out,err=s.Reserve(ctx,bc.Request{ID:os.Args[3],Version:"0.0.0+unknown",Commit:"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"})
 case "migrate": out,err=s.Migrate(ctx,bc.Seed{Number:70,Method:"legacy",Commit:"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",Command:"inspect VERSION <&> history",Evidence:"synthetic continuity evidence",CheckedTime:"2026-11-05T20:00:00Z"})
 case "relocate": out,err=s.RelocateVersion(ctx,os.Args[3])
 case "check": out,err=s.CheckLocation(ctx,os.Args[3])
 default: out,err=s.Status(ctx)
 }
 if err!=nil {return err}; return json.NewEncoder(os.Stdout).Encode(out)
}
