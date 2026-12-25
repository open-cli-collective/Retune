// A tiny Retune frontend in Go, with nothing but the standard library.
//
//	go run main.go <retune program> <data folder>
package main

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"sync"
)

type message struct {
	ID     *int            `json:"id"`
	Method string          `json:"method"`
	Params json.RawMessage `json:"params"`
	Result json.RawMessage `json:"result"`
	Error  *struct {
		Message string `json:"message"`
	} `json:"error"`
}

type retune struct {
	input   io.WriteCloser
	mu      sync.Mutex
	last    int
	waiting map[int]chan message
}

// Starts Retune, and returns once it is ready.
func start(program, data string, notify func(method string, params json.RawMessage)) (*retune, error) {
	command := exec.Command(program, "--data-dir", data, "serve")
	command.Stderr = os.Stderr
	input, err := command.StdinPipe()
	if err != nil {
		return nil, err
	}
	output, err := command.StdoutPipe()
	if err != nil {
		return nil, err
	}
	if err := command.Start(); err != nil {
		return nil, err
	}
	r := &retune{input: input, waiting: map[int]chan message{}}
	ready, ended := make(chan struct{}), make(chan struct{})
	go func() {
		defer close(ended)
		// A reply can be larger than the longest line of a bufio.Scanner.
		lines := json.NewDecoder(bufio.NewReader(output))
		for {
			var m message
			if lines.Decode(&m) != nil {
				break
			}
			switch {
			case m.Method == "ready":
				close(ready)
			case m.Method != "":
				notify(m.Method, m.Params)
			case m.ID != nil:
				r.mu.Lock()
				reply := r.waiting[*m.ID]
				delete(r.waiting, *m.ID)
				r.mu.Unlock()
				reply <- m
			}
		}
		_ = command.Wait()
		r.mu.Lock()
		defer r.mu.Unlock()
		for _, reply := range r.waiting {
			close(reply)
		}
		r.waiting = nil
	}()
	select {
	case <-ready:
		return r, nil
	case <-ended:
		return nil, errors.New("Retune did not start")
	}
}

func (r *retune) ask(method string, params, result any) error {
	reply := make(chan message, 1)
	r.mu.Lock()
	if r.waiting == nil {
		r.mu.Unlock()
		return errors.New("Retune has ended")
	}
	r.last++
	id := r.last
	r.waiting[id] = reply
	line, err := json.Marshal(map[string]any{"jsonrpc": "2.0", "id": id, "method": method, "params": params})
	if err == nil {
		_, err = r.input.Write(append(line, '\n'))
	}
	r.mu.Unlock()
	if err != nil {
		return err
	}
	m, ok := <-reply
	switch {
	case !ok:
		return errors.New("Retune has ended")
	case m.Error != nil:
		return errors.New(m.Error.Message)
	case result == nil:
		return nil
	}
	return json.Unmarshal(m.Result, result)
}

func run(program, data string) error {
	r, err := start(program, data, func(method string, params json.RawMessage) {
		fmt.Printf("%s %s\n", method, params)
	})
	if err != nil {
		return err
	}
	var page struct {
		Tracks []struct {
			ID           int
			Name, Artist string
		}
	}
	if err := r.ask("listTracks", map[string]any{"sort": map[string]any{"column": "name"}}, &page); err != nil {
		return err
	}
	for _, track := range page.Tracks {
		fmt.Printf("%4d  %s, %s\n", track.ID, track.Name, track.Artist)
	}
	if len(page.Tracks) > 0 {
		if err := r.ask("playLibrary", map[string]any{"sort": map[string]any{"column": "name"}}, nil); err != nil {
			return err
		}
		if err := r.ask("waitUntilIdle", map[string]any{}, nil); err != nil {
			return err
		}
	}
	// Retune ends with its input.
	return r.input.Close()
}

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "Usage: go run main.go <retune program> <data folder>")
		os.Exit(2)
	}
	if err := run(os.Args[1], os.Args[2]); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
