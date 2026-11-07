// Export semantic compatibility vectors using the official first-party Go API.
// Run from a verified go-versioning checkout; see README.md in this directory.
package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"runtime"
	"strings"
	"time"

	versioning "github.com/marcuoli/go-versioning"
)

type vector struct {
	Operation string `json:"operation"`
	Name      string `json:"name"`
	Input     any    `json:"input"`
	Accepted  bool   `json:"accepted"`
	Output    any    `json:"output,omitempty"`
}
type fixture struct {
	Schema       int      `json:"schema"`
	SourceModule string   `json:"source_module"`
	SourceCommit string   `json:"source_commit"`
	Toolchain    string   `json:"toolchain"`
	Platform     string   `json:"platform"`
	Vectors      []vector `json:"vectors"`
}

func main() {
	commit := flag.String("source-commit", "", "verified source checkout commit")
	flag.Parse()
	if len(*commit) != 40 {
		panic("a verified 40-character source commit is required")
	}
	result := fixture{Schema: 1, SourceModule: "github.com/marcuoli/go-versioning", SourceCommit: *commit, Toolchain: runtime.Version(), Platform: runtime.GOOS + "/" + runtime.GOARCH}
	add := func(op, name string, input any, output any, err error) {
		if err != nil {
			output = nil
		}
		result.Vectors = append(result.Vectors, vector{Operation: op, Name: name, Input: input, Accepted: err == nil, Output: output})
	}
	for _, value := range []string{"", "0.0.0", "1.2.3", "18446744073709551615.0.0", "0.18446744073709551615.0", "0.0.18446744073709551615", "01.2.3", "+1.2.3", "-1.2.3", "1.2", "1.2.3.4", "1.2.18446744073709551616", "18446744073709551616.0.0", " 1.2.3", "1.2.3\n", "1.２.3"} {
		core, err := versioning.ParseCore(value)
		add("parse-core", value, map[string]any{"value": value}, core.String(), err)
	}
	for _, value := range []string{"0.0.0", "1.2.3", "18446744073709551615.2.3", "1.18446744073709551615.3", "1.2.18446744073709551615"} {
		core, err := versioning.ParseCore(value)
		if err != nil {
			panic(err)
		}
		for _, bump := range []string{"", "inherit", "major", "minor", "patch", "invalid", "PATCH"} {
			next, err := core.Bump(versioning.Bump(bump))
			add("bump", value+":"+bump, map[string]any{"core": value, "bump": bump}, next.String(), err)
		}
	}
	versions := []string{"0.0.0+unknown", "1.2.3+20261107.42", "1.2.3-snapshot+20261107.42", "0.0.0+00010101.1", "0.0.0+99991231.1", "1.2.3+20240229.18446744073709551615", "18446744073709551615.0.0+20261107.1", "1.2.3+20260229.1", "1.2.3+20260230.1", "1.2.3+00000101.1", "1.2.3+20261107.0", "1.2.3+20261107.01", "1.2.3+20261107.+1", "1.2.3+20261107.18446744073709551616", "1.2.3+20261107.1.extra", "1.2.3+2026117.1", "v1.2.3+20261107.1", "1.2.3+20261107.1\n", "1.2.3-SNAPSHOT+20261107.1"}
	for _, value := range versions {
		v, err := versioning.Parse(value)
		add("parse-version", value, map[string]any{"value": value}, v.String(), err)
		var tag string
		if err == nil {
			tag, err = v.Tag()
		}
		add("version-tag", value, map[string]any{"value": value}, tag, err)
	}
	for _, value := range []string{"v1.2.3+20261107.42", "build/1.2.3+20261107.42", "v0.0.0+00010101.1", "build/0.0.0+00010101.1", "v1.2.3", "1.2.3+20261107.1", "build/1.2.3-snapshot+20261107.1", "v1.2.3-snapshot+20261107.1", "build/invalid", "v1.2.3+20260230.1", "vv1.2.3+20261107.1"} {
		v, legacy, err := versioning.ParseTag(value)
		add("parse-tag", value, map[string]any{"value": value}, map[string]any{"version": v.String(), "legacy": legacy}, err)
	}
	times := []string{"2026-11-07T02:59:59Z", "2026-11-07T03:00:00Z", "2026-11-07T00:01:00+09:00", "2026-11-07T23:59:59-08:00", "2018-11-04T02:59:59Z", "2018-11-04T03:00:00Z", "2019-02-17T01:59:59Z", "2019-02-17T02:00:00Z", "2019-02-17T03:00:00Z", "1880-01-01T03:03:00Z", "0001-01-01T00:00:00Z", "0001-01-01T01:00:00Z", "9999-12-31T23:59:59-05:00"}
	for _, stamp := range times {
		parsed, err := time.Parse(time.RFC3339, stamp)
		if err != nil {
			panic(err)
		}
		for _, bump := range []string{"inherit", "major", "minor", "patch"} {
			v, err := versioning.Next(versioning.Core{Major: 1, Minor: 2, Patch: 3}, parsed, 42, versioning.Bump(bump))
			add("next", stamp+":"+bump, map[string]any{"core": "1.2.3", "time": stamp, "pr": uint64(42), "bump": bump}, v.String(), err)
		}
	}
	for _, pr := range []uint64{0, 1, ^uint64(0)} {
		stamp := "2026-11-07T12:00:00Z"
		parsed, _ := time.Parse(time.RFC3339, stamp)
		v, err := versioning.Next(versioning.Core{}, parsed, pr, versioning.BumpInherit)
		add("next", fmt.Sprintf("PR:%d", pr), map[string]any{"core": "0.0.0", "time": stamp, "pr": pr, "bump": "inherit"}, v.String(), err)
	}
	for _, value := range []string{"", "0", "1", "18446744073709551615", "18446744073709551616", "00", "01", "+1", "-1", " 1", "1 ", "1.0", "1e2", "１"} {
		n, err := versioning.ParseBuildNumber(value)
		add("build-number", value, map[string]any{"value": value}, n, err)
	}
	full := versioning.Info{Version: "1.2.3+20261107.42", Commit: strings.Repeat("a", 40), BuildTime: "2026-11-07T12:00:00Z"}
	counter := full
	counter.OverallBuildNumber = 17
	counter.BuildCounterID = "0123456789abcdef0123456789abcdef"
	resolve := func(name string, injected, embedded versioning.Info) {
		info, err := versioning.Resolve(injected, embedded)
		add("resolve", name, map[string]any{"injected": injected, "embedded": embedded}, info, err)
	}
	resolve("unknown-no-fabricated-fields", versioning.Info{}, versioning.Info{})
	resolve("complete-injection-skips-invalid-embedded", full, versioning.Info{Version: "invalid", Commit: "private-input", BuildTime: "invalid"})
	resolve("source-only-no-fabricated-counter", versioning.Info{}, full)
	resolve("partial-matching-source", versioning.Info{Commit: full.Commit}, full)
	resolve("partial-commit-conflict", versioning.Info{Commit: strings.Repeat("b", 40)}, full)
	resolve("explicit-unknown-preserved", versioning.Info{Version: versioning.UnknownVersion}, full)
	resolve("partial-version-override", versioning.Info{Version: "2.0.0-snapshot+20261107.43"}, full)
	resolve("partial-time-override", versioning.Info{BuildTime: "2026-11-08T00:00:00Z"}, full)
	resolve("complete-counter-injection", counter, versioning.Info{})
	resolve("embedded-counter-preserved", versioning.Info{}, counter)
	resolve("embedded-counter-matching-commit", versioning.Info{Commit: full.Commit}, counter)
	resolve("embedded-counter-version-rebinding-rejected", versioning.Info{Version: versioning.UnknownVersion}, counter)
	resolve("embedded-counter-time-rebinding-rejected", versioning.Info{BuildTime: "2026-11-08T00:00:00Z"}, counter)
	resolve("complete-injection-bypasses-counter-conflict", full, counter)
	for _, value := range []string{"(devel)", "v1.2.3", "v1.2.3-rc.1", "v1.2.3+incompatible", "v1.2.3-01", "v1.2.3-00.foo", "v18446744073709551616.0.0", "v1.2.3-", "v01.2.3", "1.2.3", "v1.2.3+20261107.42", "v1.2.3-snapshot+20261107.42", "build/1.2.3+20261107.42", "invalid"} {
		em := full
		em.Version = value
		resolve("embedded:"+value, versioning.Info{}, em)
		in := full
		in.Version = value
		resolve("injected:"+value, in, versioning.Info{})
	}
	for _, value := range []string{"", strings.Repeat("A", 40), strings.Repeat("a", 64), strings.Repeat("a", 39), strings.Repeat("a", 65), strings.Repeat("g", 40), "HEAD", strings.Repeat("a", 40) + "\n"} {
		in := full
		in.Commit = value
		resolve("commit:"+value, in, versioning.Info{})
	}
	for _, value := range []string{"", "2026-11-07T12:00:00.123456789123Z", "2026-11-07T12:00:00-03:00", "2026-11-07T12:00:00+23:59", "2026-11-07T12:00:00+24:00", "2026-11-07T12:00:60Z", "2026-11-07T24:00:00Z", "2026-02-30T12:00:00Z", "2026-11-07 12:00:00Z", "2026-11-07t12:00:00z", "2026-11-07T12:00:00.Z", "2026-11-07T12:00:00,1Z", "0000-01-01T00:00:00Z", "private-input"} {
		in := full
		in.BuildTime = value
		resolve("time:"+value, in, versioning.Info{})
	}
	for _, n := range []uint64{0, 1, ^uint64(0)} {
		for _, id := range []string{"", strings.Repeat("a", 32), strings.Repeat("A", 32), strings.Repeat("a", 31), strings.Repeat("a", 33), "invalid"} {
			in := full
			in.OverallBuildNumber = n
			in.BuildCounterID = id
			resolve(fmt.Sprintf("provenance:%d:%s", n, id), in, versioning.Info{})
		}
	}
	resolve("incomplete-counter-no-commit", versioning.Info{Version: full.Version, BuildTime: full.BuildTime, OverallBuildNumber: 1, BuildCounterID: counter.BuildCounterID}, full)
	resolve("incomplete-counter-no-time", versioning.Info{Version: full.Version, Commit: full.Commit, OverallBuildNumber: 1, BuildCounterID: counter.BuildCounterID}, full)
	encoder := json.NewEncoder(os.Stdout)
	encoder.SetIndent("", "  ")
	if err := encoder.Encode(result); err != nil {
		panic(err)
	}
}
