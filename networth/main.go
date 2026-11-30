// Command skyblock-networth calculates SkyBlock networth with SkyHelper-Networth-Go.
// It is a local helper for the skyblock-mcp server: it only answers POST /networth.
package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"math"
	"net/http"
	"os"
	"runtime/debug"
	"sort"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	skycrypttypes "github.com/SkyCryptWebsite/SkyCrypt-Types"
	networth "github.com/SkyCryptWebsite/SkyHelper-Networth-Go"
)

const (
	defaultAddr = "127.0.0.1:8788"
	// A member with a full museum and every inventory stays well below this.
	maxBodyBytes = 32 << 20
	// Older cached prices are refetched before calculating.
	maxPriceAge = 10 * time.Minute
	// How long a request waits for fresh prices before using the copy in hand. The caller gives
	// up after 30 seconds, while a failing source takes the library up to a minute.
	refreshWait = 10 * time.Second
	// Glyphs of dungeon stars and the numbers of master stars.
	starGlyphs = "✪➊➋➌➍➎"
)

type request struct {
	Member json.RawMessage `json:"member"`
	Museum json.RawMessage `json:"museum"`
	Bank   float64         `json:"bank"`
	Force  bool            `json:"force"`
}

// input is a validated request, ready for the calculator.
type input struct {
	member skycrypttypes.Member
	museum *skycrypttypes.Museum
	bank   float64
	force  bool
}

type itemOut struct {
	Name  string  `json:"name"`
	Price float64 `json:"price"`
	Count int     `json:"count"`
}

type typeOut struct {
	Total float64   `json:"total"`
	Items []itemOut `json:"items"`
}

type response struct {
	Networth    float64            `json:"networth"`
	Unsoulbound float64            `json:"unsoulbound"`
	NonCosmetic float64            `json:"nonCosmetic"`
	Types       map[string]typeOut `json:"types"`
	// Seconds since the prices were downloaded.
	PricesAge int64 `json:"pricesAgeSeconds"`
}

// Set while a fresh fetch runs: against a failing source they would otherwise queue up without end.
var refreshing atomic.Bool

func main() {
	addr := os.Getenv("NETWORTH_ADDR")
	if addr == "" {
		addr = defaultAddr
	}

	// Prices and items load in the background so the listener starts at once. A failed preload
	// is retried by the first request, which then answers 503 if the sources are still down.
	go func() {
		if _, err := loadReference(false); err != nil {
			log.Printf("preload of prices and items failed: %v", err)
		}
	}()

	mux := http.NewServeMux()
	mux.HandleFunc("POST /networth", networthHandler)

	server := &http.Server{
		Addr:              addr,
		Handler:           recoverPanics(mux),
		ReadHeaderTimeout: 10 * time.Second,
		ReadTimeout:       60 * time.Second,
		WriteTimeout:      2 * time.Minute,
	}
	log.Printf("listening on %s", addr)
	log.Fatal(server.ListenAndServe())
}

func networthHandler(w http.ResponseWriter, r *http.Request) {
	in, err := parseRequest(http.MaxBytesReader(w, r.Body, maxBodyBytes))
	if err != nil {
		var tooLarge *http.MaxBytesError
		if errors.As(err, &tooLarge) {
			http.Error(w, "request body too large", http.StatusRequestEntityTooLarge)
			return
		}
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}

	pricesAge, err := loadReference(in.force)
	if err != nil {
		log.Printf("prices or items unavailable: %v", err)
		http.Error(w, "item prices are not available yet, try again shortly", http.StatusServiceUnavailable)
		return
	}

	calculator, err := networth.NewProfileNetworthCalculator(&in.member, in.museum, in.bank)
	if err != nil {
		log.Printf("networth calculation failed: %v", err)
		http.Error(w, "networth calculation failed", http.StatusInternalServerError)
		return
	}
	normal, nonCosmetic := calculator.GetNetworthAndNonCosmetic(networth.NetworthOptions{StackItems: true, IncludeItemData: true})

	out := response{
		Networth:    normal.Networth,
		Unsoulbound: normal.UnsoulboundNetworth,
		NonCosmetic: nonCosmetic.Networth,
		Types:       make(map[string]typeOut, len(normal.Types)),
		PricesAge:   int64(pricesAge.Seconds()),
	}
	for category, total := range normal.Types {
		// Sorted after stacking: stacking can raise a group's price above single items before it.
		items := total.Items
		sort.SliceStable(items, func(i, j int) bool {
			return items[i].Price > items[j].Price
		})
		list := make([]itemOut, 0, len(items))
		for _, item := range items {
			list = append(list, itemOut{Name: label(item.Name, item.ItemData), Price: item.Price, Count: item.Count})
		}
		out.Types[category] = typeOut{Total: total.Total, Items: list}
	}
	w.Header().Set("Content-Type", "application/json")
	if err := json.NewEncoder(w).Encode(out); err != nil {
		log.Printf("cannot write response: %v", err)
	}
}

// label marks an item name as the server does: fragged dungeon items, which an icon alone tells
// in game, and stars written as a count in place of their glyphs.
func label(name string, item *skycrypttypes.Item) string {
	if item == nil || item.Tag == nil || item.Tag.ExtraAttributes == nil {
		return name
	}
	attributes := item.Tag.ExtraAttributes
	if strings.HasPrefix(attributes.Id, "STARRED_") && !strings.Contains(name, "⚚") {
		name += " (fragged)"
	}
	stars := max(number(attributes.UpgradeLevel), number(attributes.DungeonItemLevel))
	if stars == 0 {
		return name
	}
	name = strings.Map(func(r rune) rune {
		if strings.ContainsRune(starGlyphs, r) {
			return -1
		}
		return r
	}, name)
	return fmt.Sprintf("%s ★%d", strings.Join(strings.Fields(name), " "), stars)
}

// number reads a star count, which the data holds as any integer type; 0 when absent.
func number(value any) int {
	if value == nil {
		return 0
	}
	n, err := strconv.Atoi(fmt.Sprint(value))
	if err != nil {
		return 0
	}
	return n
}

// loadReference loads item prices and the Hypixel item list and returns the age of the prices.
// With force, or when they are older than maxPriceAge, it tries to refetch them, but answers with
// the old copy if that is slow or fails, which the returned age makes visible.
func loadReference(force bool) (time.Duration, error) {
	// With a copy in hand the library answers at once and refreshes it in the background.
	prices, err := networth.GetPrices(true, int64(maxPriceAge.Seconds()), 0)
	if err != nil {
		return 0, err
	}
	if _, err := networth.GetItems(true, 0, 0); err != nil {
		return 0, err
	}
	if (force || priceAge(prices) > maxPriceAge) && refreshing.CompareAndSwap(false, true) {
		fresh, ok := within(refreshWait, func() (map[string]float64, error) {
			defer refreshing.Store(false)
			if force {
				if _, err := networth.GetItems(false, 0, 0); err != nil {
					return nil, err
				}
			}
			return networth.GetPrices(false, 0, 0)
		})
		if ok {
			prices = fresh
		}
	}
	return priceAge(prices), nil
}

// within runs fetch and reports whether it succeeded before the timeout. A slow fetch keeps
// running, so that a later request finds its result in the library cache.
func within[T any](timeout time.Duration, fetch func() (T, error)) (T, bool) {
	type result struct {
		value T
		err   error
	}
	done := make(chan result, 1)
	go func() {
		defer func() {
			if recovered := recover(); recovered != nil {
				done <- result{err: fmt.Errorf("panic while refreshing: %v", recovered)}
			}
		}()
		value, err := fetch()
		done <- result{value, err}
	}()
	select {
	case r := <-done:
		if r.err != nil {
			log.Printf("refresh failed, using the cached copy: %v", r.err)
		}
		return r.value, r.err == nil
	case <-time.After(timeout):
		log.Printf("refresh is slow, using the cached copy")
		var none T
		return none, false
	}
}

// priceAge reads the download time the library stores under "lastUpdated".
func priceAge(prices map[string]float64) time.Duration {
	updated, ok := prices["lastUpdated"]
	if !ok {
		return 0
	}
	return time.Since(time.Unix(int64(updated), 0))
}

func parseRequest(body io.Reader) (input, error) {
	var req request
	if err := json.NewDecoder(body).Decode(&req); err != nil {
		return input{}, fmt.Errorf("invalid request body: %w", err)
	}
	if isAbsent(req.Member) {
		return input{}, errors.New(`"member" is required`)
	}
	if math.IsNaN(req.Bank) || math.IsInf(req.Bank, 0) || req.Bank < 0 {
		return input{}, errors.New(`"bank" must be a non-negative number`)
	}

	var in input
	if err := json.Unmarshal(req.Member, &in.member); err != nil {
		return input{}, fmt.Errorf(`invalid "member": %w`, err)
	}
	if !isAbsent(req.Museum) {
		var museum skycrypttypes.Museum
		if err := json.Unmarshal(req.Museum, &museum); err != nil {
			return input{}, fmt.Errorf(`invalid "museum": %w`, err)
		}
		in.museum = &museum
	}
	in.bank = req.Bank
	in.force = req.Force
	return in, nil
}

func isAbsent(raw json.RawMessage) bool {
	return len(raw) == 0 || string(raw) == "null"
}

func recoverPanics(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		defer func() {
			if recovered := recover(); recovered != nil {
				log.Printf("panic while handling %s %s: %v\n%s", r.Method, r.URL.Path, recovered, debug.Stack())
				http.Error(w, "internal error", http.StatusInternalServerError)
			}
		}()
		next.ServeHTTP(w, r)
	})
}
